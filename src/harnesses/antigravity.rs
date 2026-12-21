use crate::ipc::send_udp_event;
use crate::sqlite_ro;
use crate::state::{AuroraEvent, AuroraStore, SessionStatus};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const STEP_STATUS_PENDING: i64 = 1;
const STEP_STATUS_RUNNING: i64 = 2;
const STEP_STATUS_CANCELED: i64 = 6;
const STEP_STATUS_GENERATING: i64 = 8;
const STEP_STATUS_WAITING: i64 = 9;
const STEP_STATUS_QUEUED: i64 = 11;
const STEP_STATUS_INTERRUPTED: i64 = 12;

const FEEDBACK_DECAY_SECS: u64 = 300;
const FEEDBACK_MTIME_WINDOW_SECS: u64 = 120;

struct RootDef {
    harness: &'static str,
    dir_name: &'static str,
}

const ROOTS: &[RootDef] = &[
    RootDef {
        harness: "antigravity",
        dir_name: "antigravity",
    },
    RootDef {
        harness: "antigravity-ide",
        dir_name: "antigravity-ide",
    },
    RootDef {
        harness: "antigravity-cli",
        dir_name: "antigravity-cli",
    },
];

#[derive(Clone)]
struct ActiveRoot {
    harness: String,
    root_dir: PathBuf,
    brain_dir: PathBuf,
    convs_dir: PathBuf,
}

type FilePairSig = (u64, Option<SystemTime>, u64, Option<SystemTime>);

#[derive(Debug, Default, Clone)]
struct ConvState {
    tx_offset: u64,
    subagent_count: u32,
    pending_input_tools: u32,
    pending_other_tools: u32,
    running_bg_steps: HashSet<u64>,
    db_has_active_step: bool,
    turn_requested_feedback: bool,
    db_waiting_label: Option<String>,
    db_sig: FilePairSig,
}

pub fn waiting_step_label(step_type: i64) -> &'static str {
    match step_type {
        21 | 100 | 112 => "COMMAND APPROVAL",
        138 => "AWAITING INPUT",
        82 => "AWAITING USER",
        5 | 86 | 87 | 92 => "FILE PERMISSION",
        56 | 61 => "BROWSER APPROVAL",
        38 => "MCP APPROVAL",
        _ => "AWAITING APPROVAL",
    }
}

fn file_sig(path: &Path) -> (u64, Option<SystemTime>) {
    match fs::metadata(path) {
        Ok(m) => (m.len(), m.modified().ok()),
        Err(_) => (0, None),
    }
}

fn db_pair_sig(db_path: &Path) -> FilePairSig {
    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    let (dl, dm) = file_sig(db_path);
    let (wl, wm) = file_sig(&wal_path);
    (dl, dm, wl, wm)
}

fn is_active_step_status(status: i64) -> bool {
    matches!(
        status,
        STEP_STATUS_PENDING | STEP_STATUS_RUNNING | STEP_STATUS_GENERATING | STEP_STATUS_QUEUED
    )
}

fn is_canceled_step_status(status: i64) -> bool {
    matches!(status, STEP_STATUS_CANCELED | STEP_STATUS_INTERRUPTED)
}

pub fn start_watcher(
    store: Arc<Mutex<AuroraStore>>,
    wakeup: Arc<dyn Fn() + Send + Sync>,
    shutdown: Arc<AtomicBool>,
) {
    std::thread::Builder::new()
        .name("aurora-agy-watch".into())
        .spawn(move || {
            let Some(home) = dirs::home_dir() else {
                return;
            };
            let gemini_dir = home.join(".gemini");
            let mut active_roots: Vec<ActiveRoot> = Vec::new();

            for r in ROOTS {
                let root_dir = gemini_dir.join(r.dir_name);
                let brain_dir = root_dir.join("brain");
                let convs_dir = root_dir.join("conversations");
                if brain_dir.is_dir() || convs_dir.is_dir() {
                    active_roots.push(ActiveRoot {
                        harness: r.harness.to_string(),
                        root_dir,
                        brain_dir,
                        convs_dir,
                    });
                }
            }

            if active_roots.is_empty() {
                return;
            }

            let mut states: HashMap<(String, String), ConvState> = HashMap::new();
            let mut summary_sigs: HashMap<String, FilePairSig> = HashMap::new();
            let mut cached_summaries: HashMap<
                String,
                HashMap<String, sqlite_ro::ConversationSummary>,
            > = HashMap::new();

            // Startup scan for recently modified transcripts & conversation DBs (last 30 minutes)
            let cutoff = SystemTime::now()
                .checked_sub(Duration::from_secs(30 * 60))
                .unwrap_or(SystemTime::UNIX_EPOCH);

            for root in &active_roots {
                if root.brain_dir.is_dir() {
                    if let Ok(entries) = fs::read_dir(&root.brain_dir) {
                        for entry in entries.flatten() {
                            let tx_path = entry
                                .path()
                                .join(".system_generated")
                                .join("logs")
                                .join("transcript.jsonl");
                            if let Ok(meta) = fs::metadata(&tx_path) {
                                if meta.modified().unwrap_or(SystemTime::UNIX_EPOCH) >= cutoff {
                                    process_transcript_growth(
                                        &root.harness,
                                        &tx_path,
                                        &mut states,
                                        &store,
                                        &wakeup,
                                        true,
                                    );
                                }
                            }
                        }
                    }
                }

                if root.convs_dir.is_dir() {
                    if let Ok(entries) = fs::read_dir(&root.convs_dir) {
                        let mut seen_dbs: HashSet<String> = HashSet::new();
                        for entry in entries.flatten() {
                            let path = entry.path();
                            let Some(conv_id) = extract_conv_id_from_db_path(&path) else {
                                continue;
                            };
                            if !seen_dbs.insert(conv_id.clone()) {
                                continue;
                            }
                            let db_path = root.convs_dir.join(format!("{conv_id}.db"));
                            let sig = db_pair_sig(&db_path);
                            let latest = sig.1.max(sig.3).unwrap_or(SystemTime::UNIX_EPOCH);
                            if latest >= cutoff {
                                sync_conv_db(
                                    &root.harness,
                                    &conv_id,
                                    &db_path,
                                    sig,
                                    &mut states,
                                    &store,
                                    &wakeup,
                                    true,
                                );
                            }
                        }
                    }
                }

                let summaries_db = root.root_dir.join("conversation_summaries.db");
                if summaries_db.exists() {
                    summary_sigs.insert(root.harness.clone(), db_pair_sig(&summaries_db));
                    if let Some(summaries) = sqlite_ro::read_conversation_summaries(&summaries_db) {
                        for (conv_id, summary) in &summaries {
                            if summary.is_actively_running() {
                                let db_path = root.convs_dir.join(format!("{conv_id}.db"));
                                let key = (root.harness.clone(), conv_id.clone());
                                if db_path.exists()
                                    && states
                                        .get(&key)
                                        .map(|s| s.db_sig == (0, None, 0, None))
                                        .unwrap_or(true)
                                {
                                    let sig = db_pair_sig(&db_path);
                                    sync_conv_db(
                                        &root.harness,
                                        conv_id,
                                        &db_path,
                                        sig,
                                        &mut states,
                                        &store,
                                        &wakeup,
                                        true,
                                    );
                                }
                                let needs_running = if let Ok(g) = store.lock() {
                                    let skey = format!("{}:{conv_id}", root.harness);
                                    g.sessions
                                        .get(&skey)
                                        .map(|s| s.status == SessionStatus::Idle)
                                        .unwrap_or(true)
                                } else {
                                    false
                                };
                                if needs_running {
                                    let label = if summary.status == "CASCADE_RUN_STATUS_IDLE" {
                                        "BACKGROUND TASK".to_string()
                                    } else {
                                        "ACTIVE".to_string()
                                    };
                                    if let Ok(mut g) = store.lock() {
                                        g.apply_event(AuroraEvent {
                                            harness: root.harness.clone(),
                                            session_id: conv_id.clone(),
                                            status: SessionStatus::Running,
                                            subagent_count: 0,
                                            label,
                                            is_error: false,
                                            pulse: true,
                                            decay_secs: None,
                                        });
                                    }
                                    wakeup();
                                }
                            }
                        }
                        cached_summaries.insert(root.harness.clone(), summaries);
                    }
                }
            }

            // Watch brain and conversations directories for live changes
            let (tx, rx) = std::sync::mpsc::channel();
            let mut watcher: RecommendedWatcher = match notify::recommended_watcher(move |res| {
                let _ = tx.send(res);
            }) {
                Ok(w) => w,
                Err(_) => return,
            };

            for root in &active_roots {
                if root.brain_dir.is_dir() {
                    let _ = watcher.watch(&root.brain_dir, RecursiveMode::Recursive);
                }
                if root.convs_dir.is_dir() {
                    let _ = watcher.watch(&root.convs_dir, RecursiveMode::NonRecursive);
                }
            }

            let mut last_poll = Instant::now();

            while !shutdown.load(Ordering::Relaxed) {
                match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(Ok(event)) => {
                        if matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_)) {
                            for path in event.paths {
                                let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                                if fname == "transcript.jsonl" {
                                    if let Some(root) = classify_root(&path, &active_roots) {
                                        process_transcript_growth(
                                            &root.harness,
                                            &path,
                                            &mut states,
                                            &store,
                                            &wakeup,
                                            false,
                                        );
                                    }
                                } else if fname.ends_with(".metadata.json") {
                                    if let Some(root) = classify_root(&path, &active_roots) {
                                        if let Some(conv_id) =
                                            extract_conv_id_from_metadata(&path, &root.brain_dir)
                                        {
                                            if file_requests_feedback(&path) {
                                                let st = states
                                                    .entry((root.harness.clone(), conv_id))
                                                    .or_default();
                                                st.turn_requested_feedback = true;
                                            }
                                        }
                                    }
                                } else if fname.ends_with(".db") || fname.ends_with(".db-wal") {
                                    if let Some(root) = classify_root(&path, &active_roots) {
                                        if let Some(conv_id) = extract_conv_id_from_db_path(&path) {
                                            let db_path =
                                                root.convs_dir.join(format!("{conv_id}.db"));
                                            let sig = db_pair_sig(&db_path);
                                            let key = (root.harness.clone(), conv_id.clone());
                                            if states.get(&key).map(|s| s.db_sig) != Some(sig) {
                                                sync_conv_db(
                                                    &root.harness,
                                                    &conv_id,
                                                    &db_path,
                                                    sig,
                                                    &mut states,
                                                    &store,
                                                    &wakeup,
                                                    false,
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Ok(Err(_)) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }

                if last_poll.elapsed() >= Duration::from_millis(500) {
                    last_poll = Instant::now();
                    poll_active_sessions(
                        &active_roots,
                        &mut states,
                        &mut summary_sigs,
                        &mut cached_summaries,
                        &store,
                        &wakeup,
                    );
                }
            }
        })
        .ok();
}

fn classify_root<'a>(path: &Path, roots: &'a [ActiveRoot]) -> Option<&'a ActiveRoot> {
    roots.iter().find(|r| path.starts_with(&r.root_dir))
}

fn extract_conv_id(tx_path: &Path) -> String {
    // <brain>/<conv-id>/.system_generated/logs/transcript.jsonl
    tx_path
        .ancestors()
        .nth(3)
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string()
}

fn extract_conv_id_from_metadata(path: &Path, brain_dir: &Path) -> Option<String> {
    let rel = path.strip_prefix(brain_dir).ok()?;
    let first = rel.components().next()?;
    let name = first.as_os_str().to_str()?;
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn extract_conv_id_from_db_path(path: &Path) -> Option<String> {
    let fname = path.file_name()?.to_str()?;
    let cid = if let Some(s) = fname.strip_suffix(".db-wal") {
        s
    } else if let Some(s) = fname.strip_suffix(".db") {
        s
    } else {
        return None;
    };
    if cid.is_empty() {
        None
    } else {
        Some(cid.to_string())
    }
}

fn file_requests_feedback(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    if let Ok(v) = serde_json::from_str::<Value>(&raw) {
        return v
            .get("requestFeedback")
            .or_else(|| v.get("RequestFeedback"))
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
    }
    raw.contains("\"requestFeedback\": true") || raw.contains("\"requestFeedback\":  true")
}

fn artifact_dir_requests_feedback(dir: &Path, max_age_secs: u64) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(max_age_secs))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    for entry in entries.flatten() {
        let path = entry.path();
        let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !fname.ends_with(".metadata.json") {
            continue;
        }
        if let Ok(meta) = fs::metadata(&path) {
            if meta.modified().unwrap_or(SystemTime::UNIX_EPOCH) >= cutoff
                && file_requests_feedback(&path)
            {
                return true;
            }
        }
    }
    false
}

fn sync_conv_db(
    harness: &str,
    conv_id: &str,
    db_path: &Path,
    sig: FilePairSig,
    states: &mut HashMap<(String, String), ConvState>,
    store: &Arc<Mutex<AuroraStore>>,
    wakeup: &Arc<dyn Fn() + Send + Sync>,
    is_startup_scan: bool,
) {
    let key = (harness.to_string(), conv_id.to_string());
    let Some(steps) = sqlite_ro::read_tail_steps(db_path, 24) else {
        return;
    };

    let waiting_step = steps.iter().find(|s| s.status == STEP_STATUS_WAITING);
    let has_active = steps.iter().any(|s| is_active_step_status(s.status));
    let first_canceled = steps
        .first()
        .map(|s| is_canceled_step_status(s.status))
        .unwrap_or(false);

    let st = states.entry(key).or_default();
    st.db_sig = sig;
    st.db_has_active_step = has_active;
    if !has_active {
        st.running_bg_steps.clear();
    }

    let ev_opt = if let Some(ws) = waiting_step {
        let label = waiting_step_label(ws.step_type).to_string();
        st.db_waiting_label = Some(label.clone());
        Some(AuroraEvent {
            harness: harness.to_string(),
            session_id: conv_id.to_string(),
            status: SessionStatus::Intervention,
            subagent_count: st.subagent_count,
            label,
            is_error: false,
            pulse: true,
            decay_secs: None,
        })
    } else if st.db_waiting_label.take().is_some() {
        if has_active {
            Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id.to_string(),
                status: SessionStatus::Running,
                subagent_count: st.subagent_count,
                label: "ACTIVE".to_string(),
                is_error: false,
                pulse: true,
                decay_secs: None,
            })
        } else if first_canceled {
            st.pending_input_tools = 0;
            st.pending_other_tools = 0;
            st.turn_requested_feedback = false;
            st.subagent_count = 0;
            Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id.to_string(),
                status: SessionStatus::Idle,
                subagent_count: 0,
                label: "CANCELED".to_string(),
                is_error: false,
                pulse: false,
                decay_secs: None,
            })
        } else if st.pending_input_tools == 0 {
            Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id.to_string(),
                status: SessionStatus::Running,
                subagent_count: st.subagent_count,
                label: "ACTIVE".to_string(),
                is_error: false,
                pulse: true,
                decay_secs: None,
            })
        } else {
            None
        }
    } else if !is_startup_scan && first_canceled && !has_active {
        let should_clear = if let Ok(g) = store.lock() {
            let store_key = format!("{harness}:{conv_id}");
            g.sessions
                .get(&store_key)
                .map(|s| {
                    s.status == SessionStatus::Running
                        || (s.status == SessionStatus::Intervention
                            && !s.is_error
                            && s.decay_after.is_none())
                })
                .unwrap_or(false)
        } else {
            false
        };
        if should_clear {
            st.pending_input_tools = 0;
            st.pending_other_tools = 0;
            st.turn_requested_feedback = false;
            st.subagent_count = 0;
            Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id.to_string(),
                status: SessionStatus::Idle,
                subagent_count: 0,
                label: "CANCELED".to_string(),
                is_error: false,
                pulse: false,
                decay_secs: None,
            })
        } else {
            None
        }
    } else if has_active && st.pending_input_tools == 0 {
        let needs_running = if let Ok(g) = store.lock() {
            let store_key = format!("{harness}:{conv_id}");
            g.sessions
                .get(&store_key)
                .map(|s| s.status == SessionStatus::Idle)
                .unwrap_or(true)
        } else {
            false
        };
        if needs_running {
            Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id.to_string(),
                status: SessionStatus::Running,
                subagent_count: st.subagent_count,
                label: "BACKGROUND TASK".to_string(),
                is_error: false,
                pulse: !is_startup_scan,
                decay_secs: None,
            })
        } else {
            None
        }
    } else {
        None
    };

    if let Some(ev) = ev_opt {
        if let Ok(mut g) = store.lock() {
            g.apply_event(ev);
        }
        wakeup();
    }
}

fn poll_active_sessions(
    roots: &[ActiveRoot],
    states: &mut HashMap<(String, String), ConvState>,
    summary_sigs: &mut HashMap<String, FilePairSig>,
    cached_summaries: &mut HashMap<String, HashMap<String, sqlite_ro::ConversationSummary>>,
    store: &Arc<Mutex<AuroraStore>>,
    wakeup: &Arc<dyn Fn() + Send + Sync>,
) {
    // 1. Reload conversation_summaries.db when changed and surface newly active/bg sessions
    for root in roots {
        let summaries_db = root.root_dir.join("conversation_summaries.db");
        if !summaries_db.exists() {
            continue;
        }
        let sig = db_pair_sig(&summaries_db);
        if summary_sigs.get(&root.harness).copied() == Some(sig) {
            continue;
        }
        summary_sigs.insert(root.harness.clone(), sig);

        if let Some(summaries) = sqlite_ro::read_conversation_summaries(&summaries_db) {
            for (conv_id, summary) in &summaries {
                if !summary.is_actively_running() {
                    continue;
                }
                let needs_running = if let Ok(g) = store.lock() {
                    let skey = format!("{}:{conv_id}", root.harness);
                    g.sessions
                        .get(&skey)
                        .map(|s| s.status == SessionStatus::Idle)
                        .unwrap_or(true)
                } else {
                    false
                };
                if !needs_running {
                    continue;
                }
                let db_path = root.convs_dir.join(format!("{conv_id}.db"));
                if db_path.exists() {
                    let db_sig = db_pair_sig(&db_path);
                    let key = (root.harness.clone(), conv_id.clone());
                    if states.get(&key).map(|s| s.db_sig) != Some(db_sig) {
                        sync_conv_db(
                            &root.harness,
                            conv_id,
                            &db_path,
                            db_sig,
                            states,
                            store,
                            wakeup,
                            false,
                        );
                    }
                }
                let still_needs_running = if let Ok(g) = store.lock() {
                    let skey = format!("{}:{conv_id}", root.harness);
                    g.sessions
                        .get(&skey)
                        .map(|s| s.status == SessionStatus::Idle)
                        .unwrap_or(true)
                } else {
                    false
                };
                if still_needs_running {
                    let label = if summary.status == "CASCADE_RUN_STATUS_IDLE" {
                        "BACKGROUND TASK".to_string()
                    } else {
                        "ACTIVE".to_string()
                    };
                    if let Ok(mut g) = store.lock() {
                        g.apply_event(AuroraEvent {
                            harness: root.harness.clone(),
                            session_id: conv_id.clone(),
                            status: SessionStatus::Running,
                            subagent_count: 0,
                            label,
                            is_error: false,
                            pulse: true,
                            decay_secs: None,
                        });
                    }
                    wakeup();
                }
            }
            cached_summaries.insert(root.harness.clone(), summaries);
        }
    }

    // Snapshot non-idle Antigravity sessions from store (with age for silent heartbeat)
    let now = Instant::now();
    let tracked: Vec<(String, String, SessionStatus, bool, bool, Duration)> =
        if let Ok(g) = store.lock() {
            g.sessions
                .values()
                .filter(|s| {
                    s.status != SessionStatus::Idle && roots.iter().any(|r| r.harness == s.harness)
                })
                .map(|s| {
                    (
                        s.harness.clone(),
                        s.session_id.clone(),
                        s.status,
                        s.is_error,
                        s.decay_after.is_some(),
                        now.saturating_duration_since(s.last_event_at),
                    )
                })
                .collect()
        } else {
            return;
        };

    // 2. Check per-conversation SQLite DBs, enforce Intervention, clear truly idle, and refresh heartbeats
    for (harness, conv_id, cur_status, is_error, has_decay, age) in &tracked {
        let Some(root) = roots.iter().find(|r| &r.harness == harness) else {
            continue;
        };
        let db_path = root.convs_dir.join(format!("{conv_id}.db"));
        if db_path.exists() {
            let sig = db_pair_sig(&db_path);
            let key = (harness.clone(), conv_id.clone());
            if states.get(&key).map(|s| s.db_sig) != Some(sig) {
                sync_conv_db(
                    harness, conv_id, &db_path, sig, states, store, wakeup, false,
                );
            }
        }

        let key = (harness.clone(), conv_id.clone());
        if *cur_status == SessionStatus::Running {
            if let Some(st) = states.get(&key) {
                let reapply_label = if let Some(lbl) = &st.db_waiting_label {
                    Some(lbl.clone())
                } else if st.pending_input_tools > 0 {
                    Some("AWAITING INPUT".to_string())
                } else {
                    None
                };
                if let Some(label) = reapply_label {
                    let ev = AuroraEvent {
                        harness: harness.clone(),
                        session_id: conv_id.clone(),
                        status: SessionStatus::Intervention,
                        subagent_count: st.subagent_count,
                        label,
                        is_error: false,
                        pulse: true,
                        decay_secs: None,
                    };
                    if let Ok(mut g) = store.lock() {
                        g.apply_event(ev);
                    }
                    wakeup();
                    continue;
                }
            }
        }

        let summary_opt = cached_summaries.get(harness).and_then(|m| m.get(conv_id));
        if let Some(summary) = summary_opt {
            if summary.is_truly_idle() {
                let (waiting_db, pending_input, db_active, requested_feedback) = states
                    .get(&key)
                    .map(|s| {
                        (
                            s.db_waiting_label.is_some(),
                            s.pending_input_tools > 0,
                            s.db_has_active_step,
                            s.turn_requested_feedback,
                        )
                    })
                    .unwrap_or((false, false, false, false));

                let is_clearable = *cur_status == SessionStatus::Running
                    || (*cur_status == SessionStatus::Intervention && !*is_error && !*has_decay);
                if !waiting_db && !pending_input && !db_active && is_clearable {
                    let st = states.entry(key).or_default();
                    st.subagent_count = 0;
                    let ev = if requested_feedback {
                        st.turn_requested_feedback = false;
                        AuroraEvent {
                            harness: harness.clone(),
                            session_id: conv_id.clone(),
                            status: SessionStatus::Intervention,
                            subagent_count: 0,
                            label: "AWAITING FEEDBACK".to_string(),
                            is_error: false,
                            pulse: true,
                            decay_secs: Some(FEEDBACK_DECAY_SECS),
                        }
                    } else {
                        AuroraEvent {
                            harness: harness.clone(),
                            session_id: conv_id.clone(),
                            status: SessionStatus::Idle,
                            subagent_count: 0,
                            label: "READY".to_string(),
                            is_error: false,
                            pulse: false,
                            decay_secs: None,
                        }
                    };
                    if let Ok(mut g) = store.lock() {
                        g.apply_event(ev);
                    }
                    wakeup();
                    continue;
                }
            }
        }

        // Silent heartbeat so long-running background tasks never hit stale_running_after (180s)
        if *cur_status == SessionStatus::Running && *age >= Duration::from_secs(30) {
            let still_active = summary_opt
                .map(|s| s.is_actively_running())
                .unwrap_or(false)
                || (db_path.exists() && sqlite_ro::has_active_step(&db_path));
            if still_active {
                if let Ok(mut g) = store.lock() {
                    g.touch_running_session(harness, conv_id);
                }
            }
        }
    }
}

fn process_transcript_growth(
    harness: &str,
    path: &Path,
    states: &mut HashMap<(String, String), ConvState>,
    store: &Arc<Mutex<AuroraStore>>,
    wakeup: &Arc<dyn Fn() + Send + Sync>,
    tail_only_on_init: bool,
) {
    let Ok(mut file) = File::open(path) else {
        return;
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return;
    };

    let conv_id = extract_conv_id(path);
    let key = (harness.to_string(), conv_id.clone());
    let prev = states.get(&key).map(|s| s.tx_offset).unwrap_or(0);
    let start_pos = if tail_only_on_init && prev == 0 && len > 32768 {
        len.saturating_sub(32768)
    } else if len < prev {
        0
    } else {
        prev
    };

    if file.seek(SeekFrom::Start(start_pos)).is_err() {
        return;
    }

    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let st = states.entry(key).or_default();
    let mut latest_event: Option<AuroraEvent> = None;

    // If seeking mid-line on initial tail, discard partial first line
    if tail_only_on_init && start_pos > 0 {
        let _ = reader.read_line(&mut line);
        line.clear();
    }

    while let Ok(n) = reader.read_line(&mut line) {
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            if let Some(ev) = parse_transcript_line_stateful(harness, &conv_id, trimmed, st) {
                latest_event = Some(ev);
            }
        }
        line.clear();
    }

    st.tx_offset = len;

    if let Some(ev) = latest_event {
        if let Ok(mut g) = store.lock() {
            g.apply_event(ev);
        }
        wakeup();
    }
}

fn json_value_bool_true(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.eq_ignore_ascii_case("true") {
                return true;
            }
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                return json_value_bool_true(&parsed);
            }
            false
        }
        _ => false,
    }
}

fn value_has_key_true(v: &Value, keys: &[&str]) -> bool {
    match v {
        Value::Object(map) => {
            for k in keys {
                if let Some(child) = map.get(*k) {
                    if json_value_bool_true(child) {
                        return true;
                    }
                }
            }
            for child in map.values() {
                if value_has_key_true(child, keys) {
                    return true;
                }
            }
            false
        }
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.starts_with('{') {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    return value_has_key_true(&parsed, keys);
                }
            }
            false
        }
        _ => false,
    }
}

fn call_requests_feedback(call: &Value) -> bool {
    let Some(args) = call.get("args") else {
        return false;
    };
    value_has_key_true(
        args,
        &[
            "RequestFeedback",
            "requestFeedback",
            "BlockedOnUser",
            "blockedOnUser",
        ],
    )
}

fn call_is_blocked_on_user(call: &Value) -> bool {
    let Some(args) = call.get("args") else {
        return false;
    };
    value_has_key_true(args, &["BlockedOnUser", "blockedOnUser"])
}

fn parse_transcript_line_stateful(
    harness: &str,
    conv_id: &str,
    line: &str,
    st: &mut ConvState,
) -> Option<AuroraEvent> {
    let v: Value = serde_json::from_str(line).ok()?;
    let line_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
    let source = v.get("source").and_then(|x| x.as_str()).unwrap_or("");

    if line_type == "USER_INPUT" {
        st.subagent_count = 0;
        st.pending_input_tools = 0;
        st.pending_other_tools = 0;
        st.turn_requested_feedback = false;
        return Some(AuroraEvent {
            harness: harness.to_string(),
            session_id: conv_id.to_string(),
            status: SessionStatus::Running,
            subagent_count: 0,
            label: "THINKING".to_string(),
            is_error: false,
            pulse: true,
            decay_secs: None,
        });
    }

    if source == "MODEL" && line_type == "PLANNER_RESPONSE" {
        if let Some(calls) = v.get("tool_calls").and_then(|x| x.as_array()) {
            if !calls.is_empty() {
                st.pending_input_tools = 0;
                st.pending_other_tools = 0;
                let mut first_name = String::new();
                for call in calls {
                    let name = call.get("name").and_then(|x| x.as_str()).unwrap_or("");
                    if first_name.is_empty() && !name.is_empty() {
                        first_name = name.to_string();
                    }
                    if call_requests_feedback(call) {
                        st.turn_requested_feedback = true;
                    }
                    if name == "ask_question"
                        || (name == "notify_user" && call_is_blocked_on_user(call))
                    {
                        st.pending_input_tools += 1;
                    } else {
                        st.pending_other_tools += 1;
                    }
                    if matches!(name, "invoke_subagent" | "swarm" | "run_workflow") {
                        st.subagent_count = (st.subagent_count + 1).min(16);
                    }
                }
                if let Some(lbl) = &st.db_waiting_label {
                    return Some(AuroraEvent {
                        harness: harness.to_string(),
                        session_id: conv_id.to_string(),
                        status: SessionStatus::Intervention,
                        subagent_count: st.subagent_count,
                        label: lbl.clone(),
                        is_error: false,
                        pulse: true,
                        decay_secs: None,
                    });
                }
                if st.pending_input_tools > 0 {
                    return Some(AuroraEvent {
                        harness: harness.to_string(),
                        session_id: conv_id.to_string(),
                        status: SessionStatus::Intervention,
                        subagent_count: st.subagent_count,
                        label: "AWAITING INPUT".to_string(),
                        is_error: false,
                        pulse: true,
                        decay_secs: None,
                    });
                }
                return Some(AuroraEvent {
                    harness: harness.to_string(),
                    session_id: conv_id.to_string(),
                    status: SessionStatus::Running,
                    subagent_count: st.subagent_count,
                    label: first_name.to_uppercase(),
                    is_error: false,
                    pulse: true,
                    decay_secs: None,
                });
            }
        }

        // PLANNER_RESPONSE without tool_calls means model completed its turn
        st.subagent_count = 0;
        st.pending_input_tools = 0;
        st.pending_other_tools = 0;
        if st.turn_requested_feedback {
            st.turn_requested_feedback = false;
            return Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id.to_string(),
                status: SessionStatus::Intervention,
                subagent_count: 0,
                label: "AWAITING FEEDBACK".to_string(),
                is_error: false,
                pulse: true,
                decay_secs: Some(FEEDBACK_DECAY_SECS),
            });
        }
        if !st.running_bg_steps.is_empty() || st.db_has_active_step {
            return Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id.to_string(),
                status: SessionStatus::Running,
                subagent_count: 0,
                label: "BACKGROUND TASK".to_string(),
                is_error: false,
                pulse: false,
                decay_secs: None,
            });
        }
        return Some(AuroraEvent {
            harness: harness.to_string(),
            session_id: conv_id.to_string(),
            status: SessionStatus::Idle,
            subagent_count: 0,
            label: "READY".to_string(),
            is_error: false,
            pulse: false,
            decay_secs: None,
        });
    }

    if source == "MODEL" && line_type == "GENERIC" {
        let step_status = v.get("status").and_then(|x| x.as_str()).unwrap_or("DONE");
        let step_idx = v.get("step_index").and_then(|x| x.as_u64());

        if step_status == "RUNNING" {
            if let Some(idx) = step_idx {
                st.running_bg_steps.insert(idx);
            }
            if st.pending_other_tools > 0 {
                st.pending_other_tools -= 1;
            }
            if let Some(lbl) = &st.db_waiting_label {
                return Some(AuroraEvent {
                    harness: harness.to_string(),
                    session_id: conv_id.to_string(),
                    status: SessionStatus::Intervention,
                    subagent_count: st.subagent_count,
                    label: lbl.clone(),
                    is_error: false,
                    pulse: true,
                    decay_secs: None,
                });
            }
            if st.pending_input_tools > 0 {
                return Some(AuroraEvent {
                    harness: harness.to_string(),
                    session_id: conv_id.to_string(),
                    status: SessionStatus::Intervention,
                    subagent_count: st.subagent_count,
                    label: "AWAITING INPUT".to_string(),
                    is_error: false,
                    pulse: true,
                    decay_secs: None,
                });
            }
            return Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id.to_string(),
                status: SessionStatus::Running,
                subagent_count: st.subagent_count,
                label: "BACKGROUND TASK".to_string(),
                is_error: false,
                pulse: true,
                decay_secs: None,
            });
        }

        let was_bg = step_idx
            .map(|idx| st.running_bg_steps.remove(&idx))
            .unwrap_or(false);
        if !was_bg {
            if st.pending_other_tools > 0 {
                st.pending_other_tools -= 1;
            } else if st.pending_input_tools > 0 {
                st.pending_input_tools -= 1;
            }
        }

        if let Some(lbl) = &st.db_waiting_label {
            return Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id.to_string(),
                status: SessionStatus::Intervention,
                subagent_count: st.subagent_count,
                label: lbl.clone(),
                is_error: false,
                pulse: true,
                decay_secs: None,
            });
        }
        if st.pending_input_tools > 0 {
            return Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id.to_string(),
                status: SessionStatus::Intervention,
                subagent_count: st.subagent_count,
                label: "AWAITING INPUT".to_string(),
                is_error: false,
                pulse: true,
                decay_secs: None,
            });
        }
        return Some(AuroraEvent {
            harness: harness.to_string(),
            session_id: conv_id.to_string(),
            status: SessionStatus::Running,
            subagent_count: st.subagent_count,
            label: "TOOL_DONE".to_string(),
            is_error: false,
            pulse: true,
            decay_secs: None,
        });
    }

    None
}

#[allow(dead_code)]
pub fn parse_transcript_line(
    harness: &str,
    conv_id: &str,
    line: &str,
    subagent_count: &mut u32,
) -> Option<AuroraEvent> {
    let mut st = ConvState {
        subagent_count: *subagent_count,
        ..Default::default()
    };
    let ev = parse_transcript_line_stateful(harness, conv_id, line, &mut st);
    *subagent_count = st.subagent_count;
    ev
}

/// Handle `aurora hook antigravity`: reads hook payload on stdin, fires UDP event,
/// and prints strict protojson response on stdout.
pub fn run_hook() -> i32 {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let (event_opt, stdout_json) = process_hook_payload(&input);
    if let Some(ev) = event_opt {
        let _ = send_udp_event(&ev);
    }
    println!("{stdout_json}");
    0
}

pub fn process_hook_payload(raw: &str) -> (Option<AuroraEvent>, String) {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return (None, "{}".to_string());
    };

    let hook_event = v
        .get("hookEventName")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let conv_id = v
        .get("conversationId")
        .and_then(|x| x.as_str())
        .unwrap_or("default")
        .to_string();

    let transcript_path = v
        .get("transcriptPath")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let harness = if transcript_path.contains("antigravity-ide") {
        "antigravity-ide"
    } else if transcript_path.contains("antigravity-cli") {
        "antigravity-cli"
    } else {
        "antigravity"
    };

    let cwd_label = v
        .get("cwd")
        .and_then(|x| x.as_str())
        .and_then(|p| Path::new(p).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    match hook_event {
        "SessionStart" => (
            Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id,
                status: SessionStatus::Idle,
                subagent_count: 0,
                label: cwd_label,
                is_error: false,
                pulse: true,
                decay_secs: None,
            }),
            "{}".to_string(),
        ),
        "PreInvocation" => (
            Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id,
                status: SessionStatus::Running,
                subagent_count: 0,
                label: if cwd_label.is_empty() {
                    "THINKING".to_string()
                } else {
                    cwd_label
                },
                is_error: false,
                pulse: true,
                decay_secs: None,
            }),
            "{}".to_string(),
        ),
        "PostInvocation" => (
            Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id,
                status: SessionStatus::Running,
                subagent_count: 0,
                label: "INVOKED".to_string(),
                is_error: false,
                pulse: true,
                decay_secs: None,
            }),
            "{}".to_string(),
        ),
        "PreToolUse" => {
            let tool_name = v
                .get("toolCall")
                .and_then(|t| t.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("");
            if matches!(tool_name, "ask_question" | "notify_user") {
                (
                    Some(AuroraEvent {
                        harness: harness.to_string(),
                        session_id: conv_id,
                        status: SessionStatus::Intervention,
                        subagent_count: 0,
                        label: "AWAITING INPUT".to_string(),
                        is_error: false,
                        pulse: true,
                        decay_secs: None,
                    }),
                    "{}".to_string(),
                )
            } else {
                (None, "{}".to_string())
            }
        }
        "PostToolUse" => {
            let tool_name = v
                .get("toolCall")
                .and_then(|t| t.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("TOOL");
            let subagent_count =
                if matches!(tool_name, "invoke_subagent" | "swarm" | "run_workflow") {
                    1
                } else {
                    0
                };

            let waiting_from_db = if !transcript_path.is_empty() {
                Path::new(transcript_path)
                    .ancestors()
                    .nth(4)
                    .map(|root| root.join("conversations").join(format!("{conv_id}.db")))
                    .and_then(|db_path| sqlite_ro::has_waiting_step(&db_path))
            } else {
                None
            };

            if let Some(step_type) = waiting_from_db {
                (
                    Some(AuroraEvent {
                        harness: harness.to_string(),
                        session_id: conv_id,
                        status: SessionStatus::Intervention,
                        subagent_count,
                        label: waiting_step_label(step_type).to_string(),
                        is_error: false,
                        pulse: true,
                        decay_secs: None,
                    }),
                    "{}".to_string(),
                )
            } else {
                (
                    Some(AuroraEvent {
                        harness: harness.to_string(),
                        session_id: conv_id,
                        status: SessionStatus::Running,
                        subagent_count,
                        label: tool_name.to_uppercase(),
                        is_error: false,
                        pulse: true,
                        decay_secs: None,
                    }),
                    "{}".to_string(),
                )
            }
        }
        "Stop" => {
            let reason = v
                .get("terminationReason")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let db_active = if !transcript_path.is_empty() {
                Path::new(transcript_path)
                    .ancestors()
                    .nth(4)
                    .map(|root| root.join("conversations").join(format!("{conv_id}.db")))
                    .map(|db_path| sqlite_ro::has_active_step(&db_path))
                    .unwrap_or(false)
            } else {
                false
            };
            // Go protojson omits scalar bool `fully_idle: false` by default.
            let default_fully_idle = transcript_path.is_empty();
            let fully_idle = v
                .get("fullyIdle")
                .and_then(|x| x.as_bool())
                .unwrap_or(default_fully_idle)
                && !db_active;
            let is_err = reason == "ERROR";

            let wants_feedback = if !is_err && fully_idle {
                v.get("artifactDirectoryPath")
                    .and_then(|x| x.as_str())
                    .map(|p| {
                        artifact_dir_requests_feedback(Path::new(p), FEEDBACK_MTIME_WINDOW_SECS)
                    })
                    .unwrap_or(false)
            } else {
                false
            };

            let (status, label, pulse, decay_secs) = if is_err {
                (SessionStatus::Intervention, "ERROR".to_string(), true, None)
            } else if wants_feedback {
                (
                    SessionStatus::Intervention,
                    "AWAITING FEEDBACK".to_string(),
                    true,
                    Some(FEEDBACK_DECAY_SECS),
                )
            } else if fully_idle {
                (SessionStatus::Idle, cwd_label, false, None)
            } else {
                let bg_label = if cwd_label.is_empty() {
                    "BACKGROUND TASK".to_string()
                } else {
                    cwd_label
                };
                (SessionStatus::Running, bg_label, false, None)
            };
            (
                Some(AuroraEvent {
                    harness: harness.to_string(),
                    session_id: conv_id,
                    status,
                    subagent_count: 0,
                    label,
                    is_error: is_err,
                    pulse,
                    decay_secs,
                }),
                r#"{"decision":"allow_stop"}"#.to_string(),
            )
        }
        _ => (None, "{}".to_string()),
    }
}

pub fn hooks_file_path() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "cannot resolve home directory".to_string())?;
    Ok(home.join(".gemini").join("config").join("hooks.json"))
}

pub fn install_hooks(exe_path: &Path, print_only: bool) -> Result<(), String> {
    let exe_str = exe_path.to_string_lossy().to_string();
    let cmd = format!("\"{}\" hook antigravity", exe_str);

    let aurora_block = json!({
        "SessionStart": [{ "type": "command", "command": cmd, "timeout": 5 }],
        "PreInvocation": [{ "type": "command", "command": cmd, "timeout": 5 }],
        "PreToolUse": [{
            "matcher": "ask_question|notify_user",
            "hooks": [{ "type": "command", "command": cmd, "timeout": 5 }]
        }],
        "PostToolUse": [{
            "matcher": "*",
            "hooks": [{ "type": "command", "command": cmd, "timeout": 5 }]
        }],
        "Stop": [{ "type": "command", "command": cmd, "timeout": 5 }]
    });

    if print_only {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "aurora-status": aurora_block }))
                .map_err(|e| e.to_string())?
        );
        return Ok(());
    }

    let path = hooks_file_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let mut root = if path.exists() {
        let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
    };

    let obj = root
        .as_object_mut()
        .ok_or_else(|| "hooks.json root must be a JSON object".to_string())?;
    obj.insert("aurora-status".to_string(), aurora_block);

    let out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    fs::write(&path, format!("{out}\n")).map_err(|e| e.to_string())?;
    println!("Installed aurora-status hooks in {}", path.display());
    Ok(())
}

pub fn uninstall_hooks() -> Result<(), String> {
    let path = hooks_file_path()?;
    if !path.exists() {
        println!("No hooks.json found at {}", path.display());
        return Ok(());
    }
    let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut root: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if let Some(obj) = root.as_object_mut() {
        if obj.remove("aurora-status").is_some() {
            let out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
            fs::write(&path, format!("{out}\n")).map_err(|e| e.to_string())?;
            println!("Removed aurora-status hooks from {}", path.display());
        } else {
            println!("aurora-status hook not present in {}", path.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_transcript_lines_accurately() {
        let mut subs = 0;

        let u = parse_transcript_line(
            "antigravity",
            "c1",
            r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE"}"#,
            &mut subs,
        )
        .unwrap();
        assert_eq!(u.status, SessionStatus::Running);

        let ask = parse_transcript_line(
            "antigravity",
            "c1",
            r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"ask_question"}]}"#,
            &mut subs,
        )
        .unwrap();
        assert_eq!(ask.status, SessionStatus::Intervention);

        let sub = parse_transcript_line(
            "antigravity",
            "c1",
            r#"{"step_index":2,"source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"invoke_subagent"}]}"#,
            &mut subs,
        )
        .unwrap();
        assert_eq!(sub.status, SessionStatus::Running);
        assert_eq!(sub.subagent_count, 1);

        let generic = parse_transcript_line(
            "antigravity",
            "c1",
            r#"{"step_index":3,"source":"MODEL","type":"GENERIC","status":"DONE"}"#,
            &mut subs,
        )
        .unwrap();
        assert_eq!(generic.status, SessionStatus::Running);

        let done = parse_transcript_line(
            "antigravity",
            "c1",
            r#"{"step_index":4,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"All set"}"#,
            &mut subs,
        )
        .unwrap();
        assert_eq!(done.status, SessionStatus::Idle);
        assert_eq!(subs, 0);
    }

    #[test]
    fn parallel_tool_call_does_not_clobber_ask_question() {
        let mut st = ConvState::default();

        let batch = parse_transcript_line_stateful(
            "antigravity",
            "c1",
            r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"update_focus"},{"name":"ask_question"}]}"#,
            &mut st,
        )
        .unwrap();
        assert_eq!(batch.status, SessionStatus::Intervention);
        assert_eq!(st.pending_other_tools, 1);
        assert_eq!(st.pending_input_tools, 1);

        // First GENERIC finishes update_focus -> MUST remain Intervention!
        let g1 = parse_transcript_line_stateful(
            "antigravity",
            "c1",
            r#"{"step_index":2,"source":"MODEL","type":"GENERIC","status":"DONE"}"#,
            &mut st,
        )
        .unwrap();
        assert_eq!(g1.status, SessionStatus::Intervention);
        assert_eq!(g1.label, "AWAITING INPUT");

        // Second GENERIC finishes ask_question -> back to Running
        let g2 = parse_transcript_line_stateful(
            "antigravity",
            "c1",
            r#"{"step_index":3,"source":"MODEL","type":"GENERIC","status":"DONE"}"#,
            &mut st,
        )
        .unwrap();
        assert_eq!(g2.status, SessionStatus::Running);
        assert_eq!(g2.label, "TOOL_DONE");
    }

    #[test]
    fn request_feedback_keeps_end_of_turn_in_intervention() {
        let mut st = ConvState::default();

        let call = parse_transcript_line_stateful(
            "antigravity",
            "c1",
            r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"write_file","args":{"ArtifactMetadata":"{\"RequestFeedback\":true,\"UserFacing\":true}"}}]}"#,
            &mut st,
        )
        .unwrap();
        assert_eq!(call.status, SessionStatus::Running);
        assert!(st.turn_requested_feedback);

        let end = parse_transcript_line_stateful(
            "antigravity",
            "c1",
            r#"{"step_index":2,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"Please review the plan."}"#,
            &mut st,
        )
        .unwrap();
        assert_eq!(end.status, SessionStatus::Intervention);
        assert_eq!(end.label, "AWAITING FEEDBACK");
        assert_eq!(end.decay_secs, Some(FEEDBACK_DECAY_SECS));
        assert!(!st.turn_requested_feedback);
    }

    #[test]
    fn hook_outputs_strict_protojson() {
        let (ev, out) = process_hook_payload(
            r#"{"hookEventName":"PreInvocation","conversationId":"abc","cwd":"/tmp/aurora"}"#,
        );
        assert_eq!(out, "{}");
        assert_eq!(ev.unwrap().status, SessionStatus::Running);

        let (ev_pre, out_pre) = process_hook_payload(
            r#"{"hookEventName":"PreToolUse","conversationId":"abc","toolCall":{"name":"ask_question"}}"#,
        );
        assert_eq!(out_pre, "{}");
        let ev_pre = ev_pre.unwrap();
        assert_eq!(ev_pre.status, SessionStatus::Intervention);
        assert_eq!(ev_pre.label, "AWAITING INPUT");

        let (ev2, out2) = process_hook_payload(
            r#"{"hookEventName":"PostToolUse","conversationId":"abc","toolCall":{"name":"run_command"}}"#,
        );
        assert_eq!(out2, "{}");
        assert_eq!(ev2.unwrap().status, SessionStatus::Running);

        let (ev3, out3) = process_hook_payload(
            r#"{"hookEventName":"Stop","conversationId":"abc","terminationReason":"NO_TOOL_CALL","fullyIdle":true}"#,
        );
        assert_eq!(out3, r#"{"decision":"allow_stop"}"#);
        assert_eq!(ev3.unwrap().status, SessionStatus::Idle);

        let (ev4, out4) = process_hook_payload(
            r#"{"hookEventName":"Stop","conversationId":"abc","terminationReason":"ERROR","fullyIdle":true}"#,
        );
        assert_eq!(out4, r#"{"decision":"allow_stop"}"#);
        assert_eq!(ev4.unwrap().status, SessionStatus::Intervention);

        let (ev5, out5) = process_hook_payload(
            r#"{"hookEventName":"Stop","conversationId":"abc","terminationReason":"NO_TOOL_CALL","fullyIdle":false}"#,
        );
        assert_eq!(out5, r#"{"decision":"allow_stop"}"#);
        let ev5 = ev5.unwrap();
        assert_eq!(ev5.status, SessionStatus::Running);
        assert_eq!(ev5.label, "BACKGROUND TASK");

        // Go protojson omits fullyIdle when false; with transcriptPath present default to Running
        let (ev6, out6) = process_hook_payload(
            r#"{"hookEventName":"Stop","conversationId":"abc","terminationReason":"NO_TOOL_CALL","transcriptPath":"/tmp/.gemini/antigravity/brain/abc/.system_generated/logs/transcript.jsonl"}"#,
        );
        assert_eq!(out6, r#"{"decision":"allow_stop"}"#);
        let ev6 = ev6.unwrap();
        assert_eq!(ev6.status, SessionStatus::Running);
        assert_eq!(ev6.label, "BACKGROUND TASK");
    }

    #[test]
    fn background_task_keeps_session_running_across_end_of_turn() {
        let mut st = ConvState::default();

        let call = parse_transcript_line_stateful(
            "antigravity",
            "bg",
            r#"{"step_index":193,"source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"run_command"}]}"#,
            &mut st,
        )
        .unwrap();
        assert_eq!(call.status, SessionStatus::Running);

        let bg_start = parse_transcript_line_stateful(
            "antigravity",
            "bg",
            r#"{"step_index":194,"source":"MODEL","type":"GENERIC","status":"RUNNING"}"#,
            &mut st,
        )
        .unwrap();
        assert_eq!(bg_start.status, SessionStatus::Running);
        assert_eq!(bg_start.label, "BACKGROUND TASK");
        assert!(st.running_bg_steps.contains(&194));

        // Model ends its turn while background task 194 is still running
        let wait_end = parse_transcript_line_stateful(
            "antigravity",
            "bg",
            r#"{"step_index":195,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"Waiting for deploy."}"#,
            &mut st,
        )
        .unwrap();
        assert_eq!(wait_end.status, SessionStatus::Running);
        assert_eq!(wait_end.label, "BACKGROUND TASK");

        // Background task finishes and model completes the turn
        let bg_done = parse_transcript_line_stateful(
            "antigravity",
            "bg",
            r#"{"step_index":194,"source":"MODEL","type":"GENERIC","status":"DONE"}"#,
            &mut st,
        )
        .unwrap();
        assert_eq!(bg_done.status, SessionStatus::Running);
        assert!(st.running_bg_steps.is_empty());

        let final_end = parse_transcript_line_stateful(
            "antigravity",
            "bg",
            r#"{"step_index":196,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"Deploy finished."}"#,
            &mut st,
        )
        .unwrap();
        assert_eq!(final_end.status, SessionStatus::Idle);
        assert_eq!(final_end.label, "READY");
    }
}
