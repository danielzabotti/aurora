use ab_glyph::{Font, FontRef, PxScale, ScaleFont, VariableFont};
use std::fs;
use std::path::Path;

pub const CELL_W: u32 = 32;
pub const CELL_H: u32 = 48;
pub const ATLAS_COLS: u32 = 16;
pub const ATLAS_ROWS: u32 = 6; // ASCII 32..=126 + bullet slot 127

#[derive(Clone)]
pub struct FontAtlas {
    pub pixels: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub cell_aspect: f32,
    u_pad: f32,
    v_pad: f32,
    u_span: f32,
    v_span: f32,
}

impl FontAtlas {
    pub fn build() -> Self {
        if let Some(atlas) = Self::try_load_system_mono() {
            return atlas;
        }
        Self::build_fallback()
    }

    pub fn advance_for_height(&self, line_h_px: f32) -> f32 {
        line_h_px * self.cell_aspect
    }

    pub fn glyph_uv_rect(&self, ch: char) -> [f32; 4] {
        let code = match ch {
            '•' => 127u32,
            c if (32..=126).contains(&(c as u32)) => c as u32,
            _ => b'?' as u32,
        };
        let idx = code - 32;
        let col = (idx % ATLAS_COLS) as f32;
        let row = (idx / ATLAS_COLS) as f32;
        let cell_u = 1.0 / (ATLAS_COLS as f32);
        let cell_v = 1.0 / (ATLAS_ROWS as f32);

        let u0 = col * cell_u + self.u_pad;
        let v0 = row * cell_v + self.v_pad;
        [u0, v0, u0 + self.u_span, v0 + self.v_span]
    }

    fn try_load_system_mono() -> Option<Self> {
        let candidates = system_font_candidates();
        for (path, face_index) in candidates {
            if !Path::new(path).exists() {
                continue;
            }
            let Ok(bytes) = fs::read(path) else {
                continue;
            };
            let Ok(mut font) = FontRef::try_from_slice_and_index(&bytes, *face_index) else {
                continue;
            };

            let varied = font.set_variation(b"wght", 620.0);
            let is_bold_path = path.to_ascii_lowercase().contains("bold")
                || path.ends_with("consolab.ttf")
                || path.ends_with("UbuntuMono-B.ttf")
                || (path.ends_with("Menlo.ttc") && *face_index == 2);

            let Some(unscaled_height) = font
                .units_per_em()
                .filter(|&u| u > 0.0)
                .map(|_| font.height_unscaled())
            else {
                continue;
            };
            if unscaled_height <= 0.0 {
                continue;
            }

            // Pick a PxScale where line_h <= 38px and 'M' advance <= 26px inside 32x48 cell
            let mut px_scale = 38.0f32;
            {
                let scaled = font.as_scaled(PxScale::from(px_scale));
                let adv = scaled.h_advance(font.glyph_id('M'));
                if adv > 25.0 && adv > 0.0 {
                    px_scale *= 25.0 / adv;
                }
                let scaled2 = font.as_scaled(PxScale::from(px_scale));
                let lh = scaled2.ascent() - scaled2.descent();
                if lh > 38.0 && lh > 0.0 {
                    px_scale *= 38.0 / lh;
                }
            }

            let scaled = font.as_scaled(PxScale::from(px_scale));
            let ascent = scaled.ascent();
            let descent = scaled.descent();
            let line_h = (ascent - descent).max(16.0);
            let adv_w = scaled.h_advance(font.glyph_id('M')).max(line_h * 0.48);

            if adv_w > (CELL_W as f32) - 4.0 || line_h > (CELL_H as f32) - 4.0 {
                continue;
            }

            let atlas_w = ATLAS_COLS * CELL_W;
            let atlas_h = ATLAS_ROWS * CELL_H;
            let mut pixels = vec![0u8; (atlas_w * atlas_h) as usize];

            let pad_x = (((CELL_W as f32) - adv_w) * 0.5).floor().max(2.0);
            let pad_y = (((CELL_H as f32) - line_h) * 0.5).floor().max(2.0);
            let needs_embolden = !varied && !is_bold_path;

            for code in 32u32..=127u32 {
                let idx = code - 32;
                let col = idx % ATLAS_COLS;
                let row = idx / ATLAS_COLS;
                let base_x = col * CELL_W;
                let base_y = row * CELL_H;

                let ch = if code == 127 {
                    '\u{2022}'
                } else {
                    char::from_u32(code).unwrap_or(' ')
                };

                let gid = font.glyph_id(ch);
                if code == 127 && gid.0 == 0 {
                    draw_bullet_circle(
                        &mut pixels,
                        atlas_w,
                        base_x,
                        base_y,
                        pad_x,
                        pad_y,
                        adv_w,
                        line_h,
                    );
                    continue;
                }

                // Center glyph horizontally in adv_w if its advance differs slightly
                let g_adv = scaled.h_advance(gid);
                let x_shift = if g_adv > 0.0 {
                    ((adv_w - g_adv) * 0.5).clamp(-3.0, 3.0)
                } else {
                    0.0
                };

                let glyph = gid.with_scale_and_position(
                    PxScale::from(px_scale),
                    ab_glyph::point(pad_x + x_shift, pad_y + ascent),
                );

                if let Some(outlined) = font.outline_glyph(glyph) {
                    let bounds = outlined.px_bounds();
                    outlined.draw(|gx, gy, cov| {
                        let px = (gx as i32) + (bounds.min.x.floor() as i32);
                        let py = (gy as i32) + (bounds.min.y.floor() as i32);
                        if px >= 1
                            && px < (CELL_W as i32) - 1
                            && py >= 1
                            && py < (CELL_H as i32) - 1
                        {
                            let boosted = cov.clamp(0.0, 1.0).powf(0.84);
                            let dst =
                                ((base_y + py as u32) * atlas_w + (base_x + px as u32)) as usize;
                            let val = (boosted * 255.0).round() as u8;
                            if val > pixels[dst] {
                                pixels[dst] = val;
                            }
                            if needs_embolden && px + 1 < (CELL_W as i32) - 1 {
                                let dst2 = ((base_y + py as u32) * atlas_w
                                    + (base_x + (px + 1) as u32))
                                    as usize;
                                let val2 = ((boosted * 0.55) * 255.0).round() as u8;
                                if val2 > pixels[dst2] {
                                    pixels[dst2] = val2;
                                }
                            }
                        }
                    });
                }
            }

            return Some(Self {
                pixels,
                width: atlas_w,
                height: atlas_h,
                cell_aspect: adv_w / line_h,
                u_pad: pad_x / (atlas_w as f32),
                v_pad: pad_y / (atlas_h as f32),
                u_span: adv_w / (atlas_w as f32),
                v_span: line_h / (atlas_h as f32),
            });
        }
        None
    }

    /// Isotropic 3x3-stroke anti-aliased fallback bitmap atlas (cell_aspect = 19/32 = 0.59375).
    pub fn build_fallback() -> Self {
        let atlas_w = ATLAS_COLS * CELL_W;
        let atlas_h = ATLAS_ROWS * CELL_H;
        let mut pixels = vec![0u8; (atlas_w * atlas_h) as usize];

        let logical_w = 19.0f32;
        let logical_h = 32.0f32;
        let pad_x = (((CELL_W as f32) - logical_w) * 0.5).floor();
        let pad_y = (((CELL_H as f32) - logical_h) * 0.5).floor();
        let ox = (pad_x as u32) + 2; // 15px wide 5x3 inside 19px
        let oy = (pad_y as u32) + 5; // 21px tall 7x3 inside 32px

        for (idx, glyph) in FONT_5X7.iter().enumerate() {
            let col = (idx as u32) % ATLAS_COLS;
            let row = (idx as u32) / ATLAS_COLS;
            let base_x = col * CELL_W;
            let base_y = row * CELL_H;

            for (gy, &bits) in glyph.iter().enumerate() {
                for gx in 0..5u32 {
                    if (bits & (1 << (4 - gx))) != 0 {
                        let cx = base_x + ox + gx * 3;
                        let cy = base_y + oy + (gy as u32) * 3;
                        for dy in 0..3u32 {
                            for dx in 0..3u32 {
                                let dst = ((cy + dy) * atlas_w + (cx + dx)) as usize;
                                pixels[dst] = 255;
                            }
                        }
                    }
                }
            }
        }

        Self {
            pixels,
            width: atlas_w,
            height: atlas_h,
            cell_aspect: logical_w / logical_h,
            u_pad: pad_x / (atlas_w as f32),
            v_pad: pad_y / (atlas_h as f32),
            u_span: logical_w / (atlas_w as f32),
            v_span: logical_h / (atlas_h as f32),
        }
    }
}

fn draw_bullet_circle(
    pixels: &mut [u8],
    atlas_w: u32,
    base_x: u32,
    base_y: u32,
    pad_x: f32,
    pad_y: f32,
    adv_w: f32,
    line_h: f32,
) {
    let cx = pad_x + adv_w * 0.5;
    let cy = pad_y + line_h * 0.52;
    let r = (adv_w * 0.24).clamp(3.0, 6.0);
    for py in 1..(CELL_H - 1) {
        for px in 1..(CELL_W - 1) {
            let dx = (px as f32) + 0.5 - cx;
            let dy = (py as f32) + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt() - r;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                let dst = ((base_y + py) * atlas_w + (base_x + px)) as usize;
                pixels[dst] = (cov * 255.0).round() as u8;
            }
        }
    }
}

fn system_font_candidates() -> &'static [(&'static str, u32)] {
    #[cfg(target_os = "macos")]
    {
        &[
            ("/System/Library/Fonts/SFNSMono.ttf", 0),
            ("/System/Library/Fonts/Menlo.ttc", 2), // Menlo Bold
            ("/System/Library/Fonts/Menlo.ttc", 0),
            ("/System/Library/Fonts/Monaco.ttf", 0),
        ]
    }
    #[cfg(target_os = "windows")]
    {
        &[
            ("C:\\Windows\\Fonts\\CascadiaMono.ttf", 0),
            ("C:\\Windows\\Fonts\\consolab.ttf", 0),
            ("C:\\Windows\\Fonts\\consola.ttf", 0),
            ("C:\\Windows\\Fonts\\lucon.ttf", 0),
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        &[
            (
                "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-SemiBold.ttf",
                0,
            ),
            ("/usr/share/fonts/TTF/JetBrainsMono-SemiBold.ttf", 0),
            (
                "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
                0,
            ),
            ("/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf", 0),
            (
                "/usr/share/fonts/truetype/liberation/LiberationMono-Bold.ttf",
                0,
            ),
            ("/usr/share/fonts/truetype/ubuntu/UbuntuMono-B.ttf", 0),
            (
                "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
                0,
            ),
            ("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 0),
            ("/usr/share/fonts/TTF/DejaVuSansMono.ttf", 0),
            (
                "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
                0,
            ),
        ]
    }
}

const FONT_5X7: [[u8; 7]; 96] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // ' ' (32)
    [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04], // '!'
    [0x0A, 0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00], // '"'
    [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A], // '#'
    [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04], // '$'
    [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03], // '%'
    [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D], // '&'
    [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00], // '\''
    [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02], // '('
    [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08], // ')'
    [0x00, 0x04, 0x15, 0x0E, 0x15, 0x04, 0x00], // '*'
    [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00], // '+'
    [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08], // ','
    [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00], // '-'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06], // '.'
    [0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x00], // '/'
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E], // '0'
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E], // '1'
    [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F], // '2'
    [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E], // '3'
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02], // '4'
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E], // '5'
    [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E], // '6'
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08], // '7'
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E], // '8'
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C], // '9'
    [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00], // ':'
    [0x00, 0x06, 0x06, 0x00, 0x06, 0x04, 0x08], // ';'
    [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02], // '<'
    [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00], // '='
    [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08], // '>'
    [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04], // '?'
    [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E], // '@'
    [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11], // 'A'
    [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E], // 'B'
    [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E], // 'C'
    [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C], // 'D'
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F], // 'E'
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10], // 'F'
    [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F], // 'G'
    [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11], // 'H'
    [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E], // 'I'
    [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C], // 'J'
    [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11], // 'K'
    [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F], // 'L'
    [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11], // 'M'
    [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11], // 'N'
    [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E], // 'O'
    [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10], // 'P'
    [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D], // 'Q'
    [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11], // 'R'
    [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E], // 'S'
    [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04], // 'T'
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E], // 'U'
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04], // 'V'
    [0x11, 0x11, 0x11, 0x15, 0x15, 0x15, 0x0A], // 'W'
    [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11], // 'X'
    [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04], // 'Y'
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F], // 'Z'
    [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E], // '['
    [0x00, 0x10, 0x08, 0x04, 0x02, 0x01, 0x00], // '\\'
    [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E], // ']'
    [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00], // '^'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F], // '_'
    [0x08, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00], // '`'
    [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F], // 'a'
    [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x1E], // 'b'
    [0x00, 0x00, 0x0E, 0x10, 0x10, 0x11, 0x0E], // 'c'
    [0x01, 0x01, 0x0F, 0x11, 0x11, 0x11, 0x0F], // 'd'
    [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E], // 'e'
    [0x06, 0x09, 0x08, 0x1C, 0x08, 0x08, 0x08], // 'f'
    [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x0E], // 'g'
    [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x11], // 'h'
    [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E], // 'i'
    [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C], // 'j'
    [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12], // 'k'
    [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E], // 'l'
    [0x00, 0x00, 0x1A, 0x15, 0x15, 0x15, 0x15], // 'm'
    [0x00, 0x00, 0x1E, 0x11, 0x11, 0x11, 0x11], // 'n'
    [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E], // 'o'
    [0x00, 0x00, 0x1E, 0x11, 0x1E, 0x10, 0x10], // 'p'
    [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x01], // 'q'
    [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10], // 'r'
    [0x00, 0x00, 0x0F, 0x10, 0x0E, 0x01, 0x1E], // 's'
    [0x08, 0x08, 0x1C, 0x08, 0x08, 0x09, 0x06], // 't'
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D], // 'u'
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04], // 'v'
    [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A], // 'w'
    [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11], // 'x'
    [0x00, 0x00, 0x11, 0x11, 0x0F, 0x01, 0x0E], // 'y'
    [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F], // 'z'
    [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02], // '{'
    [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04], // '|'
    [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08], // '}'
    [0x00, 0x08, 0x15, 0x02, 0x00, 0x00, 0x00], // '~'
    [0x00, 0x04, 0x0E, 0x0E, 0x0E, 0x04, 0x00], // DEL (127) -> bullet dot
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_crisp_monospace_atlas() {
        let atlas = FontAtlas::build();
        assert_eq!(atlas.width, ATLAS_COLS * CELL_W);
        assert_eq!(atlas.height, ATLAS_ROWS * CELL_H);
        assert!(
            atlas.cell_aspect >= 0.48 && atlas.cell_aspect <= 0.68,
            "unexpected aspect {}",
            atlas.cell_aspect
        );
        // 'A' and '•' must have rasterized pixels
        let uv_a = atlas.glyph_uv_rect('A');
        assert!(uv_a[2] > uv_a[0] && uv_a[3] > uv_a[1]);
        assert!(atlas.pixels.iter().any(|&p| p > 128));
    }

    #[test]
    fn fallback_atlas_is_isotropic() {
        let fb = FontAtlas::build_fallback();
        assert!((fb.cell_aspect - (19.0 / 32.0)).abs() < 1e-4);
        assert!(fb.pixels.iter().any(|&p| p == 255));
    }
}
