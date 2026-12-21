use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
const WAL_MAGIC_LE: u32 = 0x377f_0682;
const WAL_MAGIC_BE: u32 = 0x377f_0683;
const MAX_BTREE_DEPTH: usize = 16;
const MAX_OVERFLOW_HOPS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepRow {
    pub idx: i64,
    pub step_type: i64,
    pub status: i64,
}

struct RoSqlite {
    db: File,
    wal: Option<File>,
    wal_offsets: HashMap<u32, u64>,
    page_size: usize,
    usable_size: usize,
}

impl RoSqlite {
    fn open(path: &Path) -> Option<Self> {
        let mut db = File::open(path).ok()?;
        let mut hdr = [0u8; 100];
        db.read_exact(&mut hdr).ok()?;
        if hdr.get(0..16)? != SQLITE_MAGIC {
            return None;
        }
        let raw_ps = u16::from_be_bytes([*hdr.get(16)?, *hdr.get(17)?]);
        let page_size = if raw_ps == 1 { 65536 } else { raw_ps as usize };
        if !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
            return None;
        }
        let reserved = *hdr.get(20)? as usize;
        let usable_size = page_size.saturating_sub(reserved);
        if usable_size < 480 {
            return None;
        }

        let wal_path = PathBuf::from(format!("{}-wal", path.display()));
        let (wal, wal_offsets) = load_wal_offsets(&wal_path, page_size);

        Some(Self {
            db,
            wal,
            wal_offsets,
            page_size,
            usable_size,
        })
    }

    fn read_page(&mut self, pgno: u32) -> Option<Vec<u8>> {
        if pgno == 0 {
            return None;
        }
        let mut buf = vec![0u8; self.page_size];
        if let Some(&wal_off) = self.wal_offsets.get(&pgno) {
            let wal = self.wal.as_mut()?;
            wal.seek(SeekFrom::Start(wal_off)).ok()?;
            wal.read_exact(&mut buf).ok()?;
        } else {
            let db_off = (pgno as u64)
                .checked_sub(1)?
                .checked_mul(self.page_size as u64)?;
            self.db.seek(SeekFrom::Start(db_off)).ok()?;
            self.db.read_exact(&mut buf).ok()?;
        }
        Some(buf)
    }

    fn read_cell_payload(
        &mut self,
        page_buf: &[u8],
        cell_body_pos: usize,
        payload_len: usize,
        max_needed: usize,
    ) -> Option<Vec<u8>> {
        let u = self.usable_size;
        if u <= 35 {
            return None;
        }
        let x = u - 35;
        let m = ((u - 12) * 32) / 255 - 23;
        let target = payload_len.min(max_needed);

        if payload_len <= x {
            let end = cell_body_pos.checked_add(target)?;
            return Some(page_buf.get(cell_body_pos..end)?.to_vec());
        }

        let k = m + ((payload_len.checked_sub(m)?) % (u - 4));
        let local = if k <= x { k } else { m };
        let copy_local = local.min(target);
        let mut out = Vec::with_capacity(target);
        let local_end = cell_body_pos.checked_add(copy_local)?;
        out.extend_from_slice(page_buf.get(cell_body_pos..local_end)?);

        if out.len() >= target {
            return Some(out);
        }

        let ovf_ptr_pos = cell_body_pos.checked_add(local)?;
        let ovf_bytes = page_buf.get(ovf_ptr_pos..ovf_ptr_pos.checked_add(4)?)?;
        let mut next_ovf =
            u32::from_be_bytes([ovf_bytes[0], ovf_bytes[1], ovf_bytes[2], ovf_bytes[3]]);

        let mut hops = 0usize;
        while out.len() < target && next_ovf != 0 && hops < MAX_OVERFLOW_HOPS {
            let opage = self.read_page(next_ovf)?;
            let next_bytes = opage.get(0..4)?;
            next_ovf =
                u32::from_be_bytes([next_bytes[0], next_bytes[1], next_bytes[2], next_bytes[3]]);
            let rem = target - out.len();
            let take = rem.min(u - 4);
            let chunk_end = 4usize.checked_add(take)?;
            out.extend_from_slice(opage.get(4..chunk_end)?);
            hops += 1;
        }

        if out.len() < target {
            return None;
        }
        Some(out)
    }

    fn parse_record_header(
        &mut self,
        page_buf: &[u8],
        cell_body_pos: usize,
        payload_len: usize,
        max_cols: usize,
    ) -> Option<(Vec<u8>, usize, Vec<u64>)> {
        let initial_len = payload_len.min(4096);
        let mut rec = self.read_cell_payload(page_buf, cell_body_pos, payload_len, initial_len)?;
        let (hdr_len_u64, mut hpos) = read_varint(&rec, 0)?;
        let hdr_len = hdr_len_u64 as usize;
        if hdr_len > payload_len {
            return None;
        }
        if hdr_len > rec.len() {
            rec = self.read_cell_payload(page_buf, cell_body_pos, payload_len, hdr_len)?;
        }
        let mut serial_types = Vec::with_capacity(max_cols);
        while hpos < hdr_len && serial_types.len() < max_cols {
            let (st, next) = read_varint(&rec, hpos)?;
            serial_types.push(st);
            hpos = next;
        }
        let mut needed = hdr_len;
        for &st in &serial_types {
            needed = needed.checked_add(serial_type_len(st))?;
        }
        if needed > payload_len {
            return None;
        }
        if needed > rec.len() {
            rec = self.read_cell_payload(page_buf, cell_body_pos, payload_len, needed)?;
        }
        Some((rec, hdr_len, serial_types))
    }

    fn find_table_rootpage(&mut self, table_name: &str) -> Option<u32> {
        let mut found = None;
        self.scan_table_ascending(1, 0, 4, &mut |_rowid, rec, dpos, sts| {
            if found.is_some() || sts.len() < 4 {
                return false;
            }
            let mut off = dpos;
            let len0 = serial_type_len(sts[0]);
            let Some(col0) = rec.get(off..off.saturating_add(len0)) else {
                return true;
            };
            off = off.saturating_add(len0);

            let len1 = serial_type_len(sts[1]);
            let Some(col1) = rec.get(off..off.saturating_add(len1)) else {
                return true;
            };
            off = off.saturating_add(len1);

            let len2 = serial_type_len(sts[2]);
            off = off.saturating_add(len2);

            let len3 = serial_type_len(sts[3]);
            let Some(col3) = rec.get(off..off.saturating_add(len3)) else {
                return true;
            };

            if col0 == b"table" && col1 == table_name.as_bytes() {
                if let Some(rp) = decode_int(col3, sts[3]) {
                    if rp > 0 && rp <= u32::MAX as i64 {
                        found = Some(rp as u32);
                        return false;
                    }
                }
            }
            true
        });
        found
    }

    fn scan_table_ascending<F>(
        &mut self,
        pgno: u32,
        depth: usize,
        max_cols: usize,
        cb: &mut F,
    ) -> bool
    where
        F: FnMut(u64, &[u8], usize, &[u64]) -> bool,
    {
        if depth > MAX_BTREE_DEPTH {
            return true;
        }
        let Some(buf) = self.read_page(pgno) else {
            return true;
        };
        let bhdr = if pgno == 1 { 100 } else { 0 };
        let Some(&ptype) = buf.get(bhdr) else {
            return true;
        };
        let Some(ncells) = read_u16_be(&buf, bhdr + 3).map(|v| v as usize) else {
            return true;
        };

        match ptype {
            0x0d => {
                for i in 0..ncells {
                    let Some(ptr) = read_u16_be(&buf, bhdr + 8 + 2 * i).map(|v| v as usize) else {
                        break;
                    };
                    let Some((plen_u64, pos1)) = read_varint(&buf, ptr) else {
                        continue;
                    };
                    let Some((rowid, body_pos)) = read_varint(&buf, pos1) else {
                        continue;
                    };
                    if let Some((rec, dpos, sts)) =
                        self.parse_record_header(&buf, body_pos, plen_u64 as usize, max_cols)
                    {
                        if !cb(rowid, &rec, dpos, &sts) {
                            return false;
                        }
                    }
                }
            }
            0x05 => {
                for i in 0..ncells {
                    let Some(ptr) = read_u16_be(&buf, bhdr + 12 + 2 * i).map(|v| v as usize) else {
                        break;
                    };
                    let Some(left_child) = read_u32_be(&buf, ptr) else {
                        continue;
                    };
                    if !self.scan_table_ascending(left_child, depth + 1, max_cols, cb) {
                        return false;
                    }
                }
                if let Some(right_child) = read_u32_be(&buf, bhdr + 8) {
                    if !self.scan_table_ascending(right_child, depth + 1, max_cols, cb) {
                        return false;
                    }
                }
            }
            _ => {}
        }
        true
    }

    fn scan_table_descending<F>(
        &mut self,
        pgno: u32,
        depth: usize,
        max_cols: usize,
        cb: &mut F,
    ) -> bool
    where
        F: FnMut(u64, &[u8], usize, &[u64]) -> bool,
    {
        if depth > MAX_BTREE_DEPTH {
            return true;
        }
        let Some(buf) = self.read_page(pgno) else {
            return true;
        };
        let bhdr = if pgno == 1 { 100 } else { 0 };
        let Some(&ptype) = buf.get(bhdr) else {
            return true;
        };
        let Some(ncells) = read_u16_be(&buf, bhdr + 3).map(|v| v as usize) else {
            return true;
        };

        match ptype {
            0x0d => {
                for i in (0..ncells).rev() {
                    let Some(ptr) = read_u16_be(&buf, bhdr + 8 + 2 * i).map(|v| v as usize) else {
                        continue;
                    };
                    let Some((plen_u64, pos1)) = read_varint(&buf, ptr) else {
                        continue;
                    };
                    let Some((rowid, body_pos)) = read_varint(&buf, pos1) else {
                        continue;
                    };
                    if let Some((rec, dpos, sts)) =
                        self.parse_record_header(&buf, body_pos, plen_u64 as usize, max_cols)
                    {
                        if !cb(rowid, &rec, dpos, &sts) {
                            return false;
                        }
                    }
                }
            }
            0x05 => {
                if let Some(right_child) = read_u32_be(&buf, bhdr + 8) {
                    if !self.scan_table_descending(right_child, depth + 1, max_cols, cb) {
                        return false;
                    }
                }
                for i in (0..ncells).rev() {
                    let Some(ptr) = read_u16_be(&buf, bhdr + 12 + 2 * i).map(|v| v as usize) else {
                        continue;
                    };
                    let Some(left_child) = read_u32_be(&buf, ptr) else {
                        continue;
                    };
                    if !self.scan_table_descending(left_child, depth + 1, max_cols, cb) {
                        return false;
                    }
                }
            }
            _ => {}
        }
        true
    }
}

fn load_wal_offsets(wal_path: &Path, expected_ps: usize) -> (Option<File>, HashMap<u32, u64>) {
    let mut committed = HashMap::new();
    let Ok(mut wal) = File::open(wal_path) else {
        return (None, committed);
    };
    let mut whdr = [0u8; 32];
    if wal.read_exact(&mut whdr).is_err() {
        return (None, committed);
    }
    let (Some(magic), Some(wal_ps), Some(salt1), Some(salt2), Some(hdr_s0), Some(hdr_s1)) = (
        read_u32_be(&whdr, 0),
        read_u32_be(&whdr, 8),
        read_u32_be(&whdr, 16),
        read_u32_be(&whdr, 20),
        read_u32_be(&whdr, 24),
        read_u32_be(&whdr, 28),
    ) else {
        return (None, committed);
    };

    let big_endian = match magic {
        WAL_MAGIC_LE => false,
        WAL_MAGIC_BE => true,
        _ => return (None, committed),
    };
    if wal_ps as usize != expected_ps {
        return (None, committed);
    }

    let (mut s0, mut s1) = wal_checksum(&whdr[0..24], 0, 0, big_endian);
    if (s0, s1) != (hdr_s0, hdr_s1) {
        return (None, committed);
    }

    let mut fhdr = [0u8; 24];
    let mut page_buf = vec![0u8; expected_ps];
    let mut pending: HashMap<u32, u64> = HashMap::new();
    let mut frame_off: u64 = 32;
    let frame_size = 24u64 + expected_ps as u64;

    loop {
        if wal.read_exact(&mut fhdr).is_err() {
            break;
        }
        if wal.read_exact(&mut page_buf).is_err() {
            break;
        }
        let (Some(pgno), Some(db_sz), Some(fs1), Some(fs2), Some(f_s0), Some(f_s1)) = (
            read_u32_be(&fhdr, 0),
            read_u32_be(&fhdr, 4),
            read_u32_be(&fhdr, 8),
            read_u32_be(&fhdr, 12),
            read_u32_be(&fhdr, 16),
            read_u32_be(&fhdr, 20),
        ) else {
            break;
        };
        if pgno == 0 || fs1 != salt1 || fs2 != salt2 {
            break;
        }
        let (ns0, ns1) = wal_checksum(&fhdr[0..8], s0, s1, big_endian);
        let (ns0, ns1) = wal_checksum(&page_buf, ns0, ns1, big_endian);
        if (ns0, ns1) != (f_s0, f_s1) {
            break;
        }
        s0 = ns0;
        s1 = ns1;

        pending.insert(pgno, frame_off + 24);
        if db_sz > 0 {
            committed.extend(pending.drain());
        }
        frame_off += frame_size;
    }

    if committed.is_empty() {
        (None, committed)
    } else {
        (Some(wal), committed)
    }
}

fn wal_checksum(bytes: &[u8], mut s0: u32, mut s1: u32, big_endian: bool) -> (u32, u32) {
    let mut chunks = bytes.chunks_exact(8);
    for c in &mut chunks {
        let (w0, w1) = if big_endian {
            (
                u32::from_be_bytes([c[0], c[1], c[2], c[3]]),
                u32::from_be_bytes([c[4], c[5], c[6], c[7]]),
            )
        } else {
            (
                u32::from_le_bytes([c[0], c[1], c[2], c[3]]),
                u32::from_le_bytes([c[4], c[5], c[6], c[7]]),
            )
        };
        s0 = s0.wrapping_add(w0).wrapping_add(s1);
        s1 = s1.wrapping_add(w1).wrapping_add(s0);
    }
    (s0, s1)
}

fn read_u16_be(buf: &[u8], pos: usize) -> Option<u16> {
    let s = buf.get(pos..pos.checked_add(2)?)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

fn read_u32_be(buf: &[u8], pos: usize) -> Option<u32> {
    let s = buf.get(pos..pos.checked_add(4)?)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_varint(buf: &[u8], pos: usize) -> Option<(u64, usize)> {
    let mut val: u64 = 0;
    for i in 0..8 {
        let b = *buf.get(pos.checked_add(i)?)?;
        val = (val << 7) | ((b & 0x7f) as u64);
        if (b & 0x80) == 0 {
            return Some((val, pos + i + 1));
        }
    }
    let last = *buf.get(pos.checked_add(8)?)?;
    val = (val << 8) | (last as u64);
    Some((val, pos + 9))
}

fn serial_type_len(st: u64) -> usize {
    match st {
        0 | 8 | 9 => 0,
        1 => 1,
        2 => 2,
        3 => 3,
        4 => 4,
        5 => 6,
        6 | 7 => 8,
        s if s >= 12 && s % 2 == 0 => ((s - 12) / 2) as usize,
        s if s >= 13 => ((s - 13) / 2) as usize,
        _ => 0,
    }
}

fn decode_int(buf: &[u8], st: u64) -> Option<i64> {
    match st {
        0 => None,
        8 => Some(0),
        9 => Some(1),
        1..=6 => {
            let n = serial_type_len(st);
            if buf.len() < n || n == 0 {
                return None;
            }
            let sign_ext = if (buf[0] & 0x80) != 0 { -1i64 } else { 0i64 };
            let mut val = sign_ext;
            for &b in &buf[..n] {
                val = (val << 8) | (b as i64);
            }
            Some(val)
        }
        _ => None,
    }
}

pub fn read_tail_steps(db_path: &Path, limit: usize) -> Option<Vec<StepRow>> {
    if limit == 0 {
        return Some(Vec::new());
    }
    let mut ro = RoSqlite::open(db_path)?;
    let steps_root = ro.find_table_rootpage("steps")?;
    let mut out = Vec::with_capacity(limit.min(32));
    ro.scan_table_descending(steps_root, 0, 3, &mut |rowid, rec, dpos, sts| {
        if sts.len() < 3 {
            return true;
        }
        let mut off = dpos;
        let len0 = serial_type_len(sts[0]);
        let Some(c0) = rec.get(off..off.saturating_add(len0)) else {
            return true;
        };
        off = off.saturating_add(len0);

        let len1 = serial_type_len(sts[1]);
        let Some(c1) = rec.get(off..off.saturating_add(len1)) else {
            return true;
        };
        off = off.saturating_add(len1);

        let len2 = serial_type_len(sts[2]);
        let Some(c2) = rec.get(off..off.saturating_add(len2)) else {
            return true;
        };

        let idx = decode_int(c0, sts[0]).unwrap_or(rowid as i64);
        let step_type = decode_int(c1, sts[1]).unwrap_or(0);
        let status = decode_int(c2, sts[2]).unwrap_or(0);
        out.push(StepRow {
            idx,
            step_type,
            status,
        });
        out.len() < limit
    });
    Some(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationSummary {
    pub status: String,
    pub not_fully_idle: bool,
    pub killed: bool,
}

impl ConversationSummary {
    pub fn is_truly_idle(&self) -> bool {
        self.killed || (self.status == "CASCADE_RUN_STATUS_IDLE" && !self.not_fully_idle)
    }

    pub fn is_actively_running(&self) -> bool {
        !self.killed
            && (self.not_fully_idle
                || self.status == "CASCADE_RUN_STATUS_RUNNING"
                || self.status == "CASCADE_RUN_STATUS_BUSY")
    }
}

pub fn has_waiting_step(db_path: &Path) -> Option<i64> {
    let steps = read_tail_steps(db_path, 24)?;
    steps
        .into_iter()
        .find(|s| s.status == 9)
        .map(|s| s.step_type)
}

pub fn has_active_step(db_path: &Path) -> bool {
    let Some(steps) = read_tail_steps(db_path, 24) else {
        return false;
    };
    steps
        .into_iter()
        .any(|s| matches!(s.status, 1 | 2 | 8 | 11))
}

pub fn read_conversation_summaries(
    summaries_db_path: &Path,
) -> Option<HashMap<String, ConversationSummary>> {
    let mut ro = RoSqlite::open(summaries_db_path)?;
    let root = ro.find_table_rootpage("conversation_summaries")?;
    let mut summaries = HashMap::new();
    ro.scan_table_ascending(root, 0, 16, &mut |_rowid, rec, dpos, sts| {
        if sts.len() < 7 {
            return true;
        }
        let mut off = dpos;
        let len0 = serial_type_len(sts[0]);
        let Some(c0) = rec.get(off..off.saturating_add(len0)) else {
            return true;
        };
        off = off.saturating_add(len0);
        for &st in &sts[1..6] {
            off = off.saturating_add(serial_type_len(st));
        }
        let len6 = serial_type_len(sts[6]);
        let Some(c6) = rec.get(off..off.saturating_add(len6)) else {
            return true;
        };
        off = off.saturating_add(len6);

        let mut not_fully_idle = false;
        let mut killed = false;
        if sts.len() > 14 {
            for &st in &sts[7..14] {
                off = off.saturating_add(serial_type_len(st));
            }
            let len14 = serial_type_len(sts[14]);
            if let Some(c14) = rec.get(off..off.saturating_add(len14)) {
                not_fully_idle = decode_int(c14, sts[14]).unwrap_or(0) != 0;
            }
            off = off.saturating_add(len14);
        }
        if sts.len() > 15 {
            let len15 = serial_type_len(sts[15]);
            if let Some(c15) = rec.get(off..off.saturating_add(len15)) {
                killed = decode_int(c15, sts[15]).unwrap_or(0) != 0;
            }
        }

        if let (Ok(cid), Ok(status)) = (std::str::from_utf8(c0), std::str::from_utf8(c6)) {
            if !cid.is_empty() && !status.is_empty() {
                summaries.insert(
                    cid.to_string(),
                    ConversationSummary {
                        status: status.to_string(),
                        not_fully_idle,
                        killed,
                    },
                );
            }
        }
        true
    });
    Some(summaries)
}

#[allow(dead_code)]
pub fn read_conversation_run_statuses(summaries_db_path: &Path) -> Option<HashMap<String, String>> {
    Some(
        read_conversation_summaries(summaries_db_path)?
            .into_iter()
            .map(|(k, v)| (k, v.status))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("aurora-sqlite-ro-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn push_varint(out: &mut Vec<u8>, mut v: u64) {
        let mut tmp = [0u8; 9];
        let mut n = 0;
        if v == 0 {
            out.push(0);
            return;
        }
        while v > 0 {
            tmp[n] = (v & 0x7f) as u8;
            v >>= 7;
            n += 1;
        }
        for i in (0..n).rev() {
            let b = tmp[i] | if i > 0 { 0x80 } else { 0 };
            out.push(b);
        }
    }

    fn build_record(cols: &[RecVal<'_>]) -> Vec<u8> {
        let mut hdr_body = Vec::new();
        let mut body = Vec::new();
        for c in cols {
            match c {
                RecVal::Null => push_varint(&mut hdr_body, 0),
                RecVal::Int(0) => push_varint(&mut hdr_body, 8),
                RecVal::Int(1) => push_varint(&mut hdr_body, 9),
                RecVal::Int(v) => {
                    if *v >= -128 && *v <= 127 {
                        push_varint(&mut hdr_body, 1);
                        body.push(*v as i8 as u8);
                    } else if *v >= -32768 && *v <= 32767 {
                        push_varint(&mut hdr_body, 2);
                        body.extend_from_slice(&(*v as i16).to_be_bytes());
                    } else {
                        push_varint(&mut hdr_body, 4);
                        body.extend_from_slice(&(*v as i32).to_be_bytes());
                    }
                }
                RecVal::Text(s) => {
                    let st = (s.len() as u64) * 2 + 13;
                    push_varint(&mut hdr_body, st);
                    body.extend_from_slice(s.as_bytes());
                }
            }
        }
        // header length includes its own varint (1 byte for small records)
        let hdr_len = (hdr_body.len() + 1) as u64;
        let mut rec = Vec::with_capacity(hdr_len as usize + body.len());
        push_varint(&mut rec, hdr_len);
        rec.extend_from_slice(&hdr_body);
        rec.extend_from_slice(&body);
        rec
    }

    enum RecVal<'a> {
        Null,
        Int(i64),
        Text(&'a str),
    }

    fn build_leaf_page(
        page_size: usize,
        is_page_1: bool,
        rows: &[(u64, Vec<u8>)],
        overflow_for: Option<(usize, u32, usize)>, // (row_idx, first_ovf_pgno, local_len)
    ) -> Vec<u8> {
        let mut page = vec![0u8; page_size];
        if is_page_1 {
            page[0..16].copy_from_slice(SQLITE_MAGIC);
            let ps_field = if page_size == 65536 {
                1u16
            } else {
                page_size as u16
            };
            page[16..18].copy_from_slice(&ps_field.to_be_bytes());
            page[18] = 2; // WAL write version
            page[19] = 2; // WAL read version
            page[20] = 0; // reserved bytes
            page[21] = 64;
            page[22] = 32;
            page[23] = 32;
        }
        let bhdr = if is_page_1 { 100 } else { 0 };
        page[bhdr] = 0x0d; // leaf table B-tree
        page[bhdr + 3..bhdr + 5].copy_from_slice(&(rows.len() as u16).to_be_bytes());

        let mut content_end = page_size;
        for (i, (rowid, rec)) in rows.iter().enumerate() {
            let mut cell = Vec::new();
            push_varint(&mut cell, rec.len() as u64);
            push_varint(&mut cell, *rowid);
            if let Some((target_idx, ovf_pgno, local_len)) = overflow_for {
                if i == target_idx {
                    cell.extend_from_slice(&rec[..local_len]);
                    cell.extend_from_slice(&ovf_pgno.to_be_bytes());
                } else {
                    cell.extend_from_slice(rec);
                }
            } else {
                cell.extend_from_slice(rec);
            }
            content_end -= cell.len();
            page[content_end..content_end + cell.len()].copy_from_slice(&cell);
            let ptr_off = bhdr + 8 + 2 * i;
            page[ptr_off..ptr_off + 2].copy_from_slice(&(content_end as u16).to_be_bytes());
        }
        page[bhdr + 5..bhdr + 7].copy_from_slice(&(content_end as u16).to_be_bytes());
        page
    }

    fn build_wal(page_size: usize, frames: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
        let salt1 = 0x1122_3344u32;
        let salt2 = 0x5566_7788u32;
        let mut whdr = [0u8; 32];
        whdr[0..4].copy_from_slice(&WAL_MAGIC_LE.to_be_bytes());
        whdr[4..8].copy_from_slice(&3007000u32.to_be_bytes());
        whdr[8..12].copy_from_slice(&(page_size as u32).to_be_bytes());
        whdr[12..16].copy_from_slice(&1u32.to_be_bytes());
        whdr[16..20].copy_from_slice(&salt1.to_be_bytes());
        whdr[20..24].copy_from_slice(&salt2.to_be_bytes());
        let (mut s0, mut s1) = wal_checksum(&whdr[0..24], 0, 0, false);
        whdr[24..28].copy_from_slice(&s0.to_be_bytes());
        whdr[28..32].copy_from_slice(&s1.to_be_bytes());

        let mut out = Vec::from(whdr);
        for (pgno, db_sz, page) in frames {
            let mut fhdr = [0u8; 24];
            fhdr[0..4].copy_from_slice(&pgno.to_be_bytes());
            fhdr[4..8].copy_from_slice(&db_sz.to_be_bytes());
            fhdr[8..12].copy_from_slice(&salt1.to_be_bytes());
            fhdr[12..16].copy_from_slice(&salt2.to_be_bytes());
            let (ns0, ns1) = wal_checksum(&fhdr[0..8], s0, s1, false);
            let (ns0, ns1) = wal_checksum(page, ns0, ns1, false);
            s0 = ns0;
            s1 = ns1;
            fhdr[16..20].copy_from_slice(&s0.to_be_bytes());
            fhdr[20..24].copy_from_slice(&s1.to_be_bytes());
            out.extend_from_slice(&fhdr);
            out.extend_from_slice(page);
        }
        out
    }

    #[test]
    fn reads_wal_committed_waiting_step_and_ignores_uncommitted_tail() {
        let dir = temp_dir("wal");
        let db_path = dir.join("conv.db");
        let wal_path = dir.join("conv.db-wal");
        let ps = 512;

        let p1 = build_leaf_page(
            ps,
            true,
            &[(
                1,
                build_record(&[
                    RecVal::Text("table"),
                    RecVal::Text("steps"),
                    RecVal::Text("steps"),
                    RecVal::Int(2),
                    RecVal::Text("CREATE TABLE steps(idx,step_type,status)"),
                ]),
            )],
            None,
        );
        // Base DB only has step 1 with status=3 (DONE)
        let p2_base = build_leaf_page(
            ps,
            false,
            &[(
                1,
                build_record(&[RecVal::Int(1), RecVal::Int(15), RecVal::Int(3)]),
            )],
            None,
        );
        let mut db = Vec::new();
        db.extend_from_slice(&p1);
        db.extend_from_slice(&p2_base);
        fs::write(&db_path, &db).unwrap();

        // WAL frame 1 (committed, db_sz=2): step 2 has status=9 (WAITING, step_type=21)
        let p2_committed = build_leaf_page(
            ps,
            false,
            &[
                (
                    1,
                    build_record(&[RecVal::Int(1), RecVal::Int(15), RecVal::Int(3)]),
                ),
                (
                    2,
                    build_record(&[RecVal::Int(2), RecVal::Int(21), RecVal::Int(9)]),
                ),
            ],
            None,
        );
        // WAL frame 2 (uncommitted, db_sz=0): step 2 changed to status=3 (DONE) - must be ignored!
        let p2_uncommitted = build_leaf_page(
            ps,
            false,
            &[
                (
                    1,
                    build_record(&[RecVal::Int(1), RecVal::Int(15), RecVal::Int(3)]),
                ),
                (
                    2,
                    build_record(&[RecVal::Int(2), RecVal::Int(21), RecVal::Int(3)]),
                ),
            ],
            None,
        );
        let wal = build_wal(ps, &[(2, 2, p2_committed), (2, 0, p2_uncommitted)]);
        fs::write(&wal_path, &wal).unwrap();

        let steps = read_tail_steps(&db_path, 10).unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(
            steps[0],
            StepRow {
                idx: 2,
                step_type: 21,
                status: 9
            }
        );
        assert_eq!(has_waiting_step(&db_path), Some(21));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_conversation_summaries_across_overflow_pages() {
        let dir = temp_dir("ovf");
        let db_path = dir.join("conversation_summaries.db");
        let ps = 512;
        let u = ps;
        let x = u - 35;
        let m = ((u - 12) * 32) / 255 - 23;

        let p1 = build_leaf_page(
            ps,
            true,
            &[(
                1,
                build_record(&[
                    RecVal::Text("table"),
                    RecVal::Text("conversation_summaries"),
                    RecVal::Text("conversation_summaries"),
                    RecVal::Int(2),
                    RecVal::Text("CREATE TABLE conversation_summaries(...)"),
                ]),
            )],
            None,
        );

        let long_title = "T".repeat(600);
        let rec_normal = build_record(&[
            RecVal::Text("conv-a"),
            RecVal::Text("short"),
            RecVal::Text("prev"),
            RecVal::Int(5),
            RecVal::Text("2026"),
            RecVal::Text("[]"),
            RecVal::Text("CASCADE_RUN_STATUS_RUNNING"),
        ]);
        let rec_ovf = build_record(&[
            RecVal::Text("conv-b"),
            RecVal::Text(&long_title),
            RecVal::Text("prev"),
            RecVal::Int(9),
            RecVal::Text("2026"),
            RecVal::Text("[]"),
            RecVal::Text("CASCADE_RUN_STATUS_IDLE"),
        ]);
        assert!(rec_ovf.len() > x);
        let k = m + ((rec_ovf.len() - m) % (u - 4));
        let local_len = if k <= x { k } else { m };

        // Leaf page 2 has conv-a (inline) and conv-b (overflowing to page 3)
        let p2 = build_leaf_page(
            ps,
            false,
            &[(1, rec_normal), (2, rec_ovf.clone())],
            Some((1, 3, local_len)),
        );

        // Overflow page 3 (single overflow page holds remaining bytes)
        let mut p3 = vec![0u8; ps];
        let rem = &rec_ovf[local_len..];
        assert!(rem.len() <= u - 4);
        p3[4..4 + rem.len()].copy_from_slice(rem);

        let mut db = Vec::new();
        db.extend_from_slice(&p1);
        db.extend_from_slice(&p2);
        db.extend_from_slice(&p3);
        fs::write(&db_path, &db).unwrap();

        let statuses = read_conversation_run_statuses(&db_path).unwrap();
        assert_eq!(
            statuses.get("conv-a").map(String::as_str),
            Some("CASCADE_RUN_STATUS_RUNNING")
        );
        assert_eq!(
            statuses.get("conv-b").map(String::as_str),
            Some("CASCADE_RUN_STATUS_IDLE")
        );

        // Silence unused warning
        let _ = RecVal::Null;
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_not_fully_idle_and_killed_from_conversation_summaries() {
        let dir = temp_dir("summaries_bg");
        let db_path = dir.join("conversation_summaries.db");
        let ps = 1024;

        let p1 = build_leaf_page(
            ps,
            true,
            &[(
                1,
                build_record(&[
                    RecVal::Text("table"),
                    RecVal::Text("conversation_summaries"),
                    RecVal::Text("conversation_summaries"),
                    RecVal::Int(2),
                    RecVal::Text("CREATE TABLE conversation_summaries(...)"),
                ]),
            )],
            None,
        );

        let rec_bg = build_record(&[
            RecVal::Text("conv-bg"),
            RecVal::Text("bg"),
            RecVal::Text(""),
            RecVal::Int(10),
            RecVal::Text("2026"),
            RecVal::Text("[]"),
            RecVal::Text("CASCADE_RUN_STATUS_IDLE"),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Int(0),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Int(1), // not_fully_idle
            RecVal::Int(0), // killed
        ]);
        let rec_idle = build_record(&[
            RecVal::Text("conv-idle"),
            RecVal::Text("idle"),
            RecVal::Text(""),
            RecVal::Int(5),
            RecVal::Text("2026"),
            RecVal::Text("[]"),
            RecVal::Text("CASCADE_RUN_STATUS_IDLE"),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Int(0),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Int(0), // not_fully_idle
            RecVal::Int(0), // killed
        ]);
        let rec_killed = build_record(&[
            RecVal::Text("conv-killed"),
            RecVal::Text("killed"),
            RecVal::Text(""),
            RecVal::Int(3),
            RecVal::Text("2026"),
            RecVal::Text("[]"),
            RecVal::Text("CASCADE_RUN_STATUS_RUNNING"),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Int(0),
            RecVal::Text(""),
            RecVal::Text(""),
            RecVal::Int(1), // not_fully_idle
            RecVal::Int(1), // killed
        ]);

        let p2 = build_leaf_page(
            ps,
            false,
            &[(1, rec_bg), (2, rec_idle), (3, rec_killed)],
            None,
        );
        let mut db = Vec::new();
        db.extend_from_slice(&p1);
        db.extend_from_slice(&p2);
        fs::write(&db_path, &db).unwrap();

        let map = read_conversation_summaries(&db_path).unwrap();
        let bg = map.get("conv-bg").unwrap();
        assert!(bg.not_fully_idle);
        assert!(bg.is_actively_running());
        assert!(!bg.is_truly_idle());

        let idle = map.get("conv-idle").unwrap();
        assert!(!idle.not_fully_idle);
        assert!(!idle.is_actively_running());
        assert!(idle.is_truly_idle());

        let killed = map.get("conv-killed").unwrap();
        assert!(killed.killed);
        assert!(!killed.is_actively_running());
        assert!(killed.is_truly_idle());

        let _ = fs::remove_dir_all(&dir);
    }
}
