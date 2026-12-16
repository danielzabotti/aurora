use crate::config::{
    Placement, MAX_GLOW_SCALE, MAX_HEIGHT_SCALE, MAX_WIDTH_SCALE, MIN_GLOW_SCALE, MIN_HEIGHT_SCALE,
    MIN_WIDTH_SCALE,
};
use crate::font::FontAtlas;
use crate::renderer::{push_text, GlyphInstance, InterpolatedVisual, UiQuadInstance};
use crate::state::{AuroraStore, VisualState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliderKind {
    Width,
    Height,
    Glow,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UiInteractionState {
    pub cursor_px: [f32; 2],
    pub dragging: Option<SliderKind>,
}

#[derive(Debug, Clone, Copy)]
pub enum UiAction {
    None,
    UpdatedDimensions,
    ChangedPlacement,
    ToggledHud,
    ToggledSpectrum,
    Closed,
}

#[derive(Debug, Clone, Copy)]
pub struct ConfigCardLayout {
    pub card_rect: [f32; 4],
    pub close_rect: [f32; 4],
    pub placement_rects: [[f32; 4]; 4],
    pub width_track: [f32; 4],
    pub width_hit: [f32; 4],
    pub height_track: [f32; 4],
    pub height_hit: [f32; 4],
    pub glow_track: [f32; 4],
    pub glow_hit: [f32; 4],
    pub reset_rect: [f32; 4],
    pub hud_rect: [f32; 4],
    pub spectrum_rect: [f32; 4],
    pub done_rect: [f32; 4],
    pub scale: f32,
}

impl ConfigCardLayout {
    pub fn compute(w_px: f32, h_px: f32, scale: f32) -> Self {
        let s = scale.max(1.0);
        let card_w = (436.0 * s).min(w_px - 24.0 * s).max(280.0 * s);
        let card_h = 288.0 * s;

        let x0 = ((w_px - card_w) * 0.5).max(8.0 * s);
        let y0 = ((h_px - card_h) * 0.5).max(12.0 * s);
        let x1 = x0 + card_w;
        let y1 = y0 + card_h;

        let pad_x = 20.0 * s;
        let close_sz = 24.0 * s;
        let close_rect = [
            x1 - pad_x - close_sz,
            y0 + 13.0 * s,
            x1 - pad_x,
            y0 + 13.0 * s + close_sz,
        ];

        let track_x0 = x0 + pad_x;
        let track_x1 = x1 - pad_x;
        let inner_w = track_x1 - track_x0;

        let gap = 8.0 * s;
        let pill_w = (inner_w - gap * 3.0) / 4.0;
        let py0 = y0 + 48.0 * s;
        let py1 = py0 + 26.0 * s;
        let placement_rects = [
            [track_x0, py0, track_x0 + pill_w, py1],
            [
                track_x0 + pill_w + gap,
                py0,
                track_x0 + 2.0 * pill_w + gap,
                py1,
            ],
            [
                track_x0 + 2.0 * (pill_w + gap),
                py0,
                track_x0 + 3.0 * pill_w + 2.0 * gap,
                py1,
            ],
            [track_x0 + 3.0 * (pill_w + gap), py0, track_x1, py1],
        ];

        let wy0 = y0 + 106.0 * s;
        let wy1 = wy0 + 8.0 * s;
        let width_track = [track_x0, wy0, track_x1, wy1];
        let width_hit = [
            track_x0 - 8.0 * s,
            wy0 - 10.0 * s,
            track_x1 + 8.0 * s,
            wy1 + 10.0 * s,
        ];

        let hy0 = y0 + 156.0 * s;
        let hy1 = hy0 + 8.0 * s;
        let height_track = [track_x0, hy0, track_x1, hy1];
        let height_hit = [
            track_x0 - 8.0 * s,
            hy0 - 10.0 * s,
            track_x1 + 8.0 * s,
            hy1 + 10.0 * s,
        ];

        let gy0 = y0 + 206.0 * s;
        let gy1 = gy0 + 8.0 * s;
        let glow_track = [track_x0, gy0, track_x1, gy1];
        let glow_hit = [
            track_x0 - 8.0 * s,
            gy0 - 10.0 * s,
            track_x1 + 8.0 * s,
            gy1 + 10.0 * s,
        ];

        let btn_y0 = y0 + 244.0 * s;
        let btn_y1 = btn_y0 + 28.0 * s;
        let reset_rect = [track_x0, btn_y0, track_x0 + 76.0 * s, btn_y1];
        let hud_rect = [
            reset_rect[2] + 10.0 * s,
            btn_y0,
            reset_rect[2] + 114.0 * s,
            btn_y1,
        ];
        let spectrum_rect = [
            hud_rect[2] + 10.0 * s,
            btn_y0,
            hud_rect[2] + 106.0 * s,
            btn_y1,
        ];
        let done_rect = [track_x1 - 84.0 * s, btn_y0, track_x1, btn_y1];

        Self {
            card_rect: [x0, y0, x1, y1],
            close_rect,
            placement_rects,
            width_track,
            width_hit,
            height_track,
            height_hit,
            glow_track,
            glow_hit,
            reset_rect,
            hud_rect,
            spectrum_rect,
            done_rect,
            scale: s,
        }
    }
}

pub fn rect_contains(rect: [f32; 4], p: [f32; 2]) -> bool {
    p[0] >= rect[0] && p[0] <= rect[2] && p[1] >= rect[1] && p[1] <= rect[3]
}

pub fn slider_value_from_x(track: [f32; 4], x: f32, min_v: f32, max_v: f32) -> f32 {
    let span = (track[2] - track[0]).max(1.0);
    let t = ((x - track[0]) / span).clamp(0.0, 1.0);
    min_v + t * (max_v - min_v)
}

pub fn slider_t_from_value(val: f32, min_v: f32, max_v: f32) -> f32 {
    ((val - min_v) / (max_v - min_v)).clamp(0.0, 1.0)
}

pub fn handle_mouse_press(
    ui: &mut UiInteractionState,
    layout: &ConfigCardLayout,
    store: &mut AuroraStore,
    pos_px: [f32; 2],
) -> UiAction {
    ui.cursor_px = pos_px;

    if rect_contains(layout.width_hit, pos_px) {
        ui.dragging = Some(SliderKind::Width);
        let v = slider_value_from_x(
            layout.width_track,
            pos_px[0],
            MIN_WIDTH_SCALE,
            MAX_WIDTH_SCALE,
        );
        store.set_dimensions(Some(v), None);
        return UiAction::UpdatedDimensions;
    }

    const PLACEMENTS: [Placement; 4] = [
        Placement::Bottom,
        Placement::Top,
        Placement::Left,
        Placement::Right,
    ];
    for (idx, p) in PLACEMENTS.iter().enumerate() {
        if rect_contains(layout.placement_rects[idx], pos_px) {
            store.placement = *p;
            store.last_activity_at = std::time::Instant::now();
            store.save_config();
            return UiAction::ChangedPlacement;
        }
    }

    if rect_contains(layout.height_hit, pos_px) {
        ui.dragging = Some(SliderKind::Height);
        let v = slider_value_from_x(
            layout.height_track,
            pos_px[0],
            MIN_HEIGHT_SCALE,
            MAX_HEIGHT_SCALE,
        );
        store.set_dimensions(None, Some(v));
        return UiAction::UpdatedDimensions;
    }

    if rect_contains(layout.glow_hit, pos_px) {
        ui.dragging = Some(SliderKind::Glow);
        let v = slider_value_from_x(layout.glow_track, pos_px[0], MIN_GLOW_SCALE, MAX_GLOW_SCALE);
        store.set_glow(v);
        return UiAction::UpdatedDimensions;
    }

    if rect_contains(layout.reset_rect, pos_px) {
        store.reset_dimensions();
        store.save_config();
        return UiAction::UpdatedDimensions;
    }

    if rect_contains(layout.hud_rect, pos_px) {
        store.hud_enabled = !store.hud_enabled;
        store.save_config();
        return UiAction::ToggledHud;
    }

    if rect_contains(layout.spectrum_rect, pos_px) {
        store.spectrum_enabled = !store.spectrum_enabled;
        store.save_config();
        return UiAction::ToggledSpectrum;
    }

    if rect_contains(layout.close_rect, pos_px)
        || rect_contains(layout.done_rect, pos_px)
        || !rect_contains(layout.card_rect, pos_px)
    {
        store.config_open = false;
        store.save_config();
        return UiAction::Closed;
    }

    UiAction::None
}

pub fn handle_cursor_move(
    ui: &mut UiInteractionState,
    layout: &ConfigCardLayout,
    store: &mut AuroraStore,
    pos_px: [f32; 2],
) -> bool {
    ui.cursor_px = pos_px;
    match ui.dragging {
        Some(SliderKind::Width) => {
            let v = slider_value_from_x(
                layout.width_track,
                pos_px[0],
                MIN_WIDTH_SCALE,
                MAX_WIDTH_SCALE,
            );
            store.set_dimensions(Some(v), None);
            true
        }
        Some(SliderKind::Height) => {
            let v = slider_value_from_x(
                layout.height_track,
                pos_px[0],
                MIN_HEIGHT_SCALE,
                MAX_HEIGHT_SCALE,
            );
            store.set_dimensions(None, Some(v));
            true
        }
        Some(SliderKind::Glow) => {
            let v =
                slider_value_from_x(layout.glow_track, pos_px[0], MIN_GLOW_SCALE, MAX_GLOW_SCALE);
            store.set_glow(v);
            true
        }
        None => false,
    }
}

pub fn handle_mouse_release(ui: &mut UiInteractionState, store: &mut AuroraStore) -> bool {
    if ui.dragging.take().is_some() {
        store.save_config();
        true
    } else {
        false
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_config_card_primitives(
    atlas: &FontAtlas,
    layout: &ConfigCardLayout,
    ui: &UiInteractionState,
    vis: &InterpolatedVisual,
    width_scale: f32,
    height_scale: f32,
    glow_scale: f32,
    hud_enabled: bool,
    spectrum_enabled: bool,
    placement: Placement,
) -> (Vec<UiQuadInstance>, Vec<GlyphInstance>) {
    let mut quads = Vec::with_capacity(16);
    let mut glyphs = Vec::with_capacity(320);
    let op = vis.config_opacity;
    if op <= 0.01 {
        return (quads, glyphs);
    }

    let s = layout.scale;
    let title_h = 16.5 * s;
    let body_h = 14.5 * s;
    let body_cw = atlas.advance_for_height(body_h);

    let accent_a = [vis.color_a[0], vis.color_a[1], vis.color_a[2], 0.95 * op];
    let accent_b = [vis.color_b[0], vis.color_b[1], vis.color_b[2], 0.95 * op];
    let crest = [
        vis.color_crest[0].max(0.68),
        vis.color_crest[1].max(0.68),
        vis.color_crest[2].max(0.68),
        op,
    ];

    // Card background
    let card_bg = [0.045, 0.058, 0.095, 0.94 * op];
    let card_border = [
        0.24 + vis.color_crest[0] * 0.25,
        0.30 + vis.color_crest[1] * 0.25,
        0.38 + vis.color_crest[2] * 0.25,
        0.60 * op,
    ];
    quads.push(UiQuadInstance {
        rect_px: layout.card_rect,
        color_a: card_bg,
        color_b: card_bg,
        border_color: card_border,
        params: [12.0 * s, 1.25 * s, 0.0, 0.0],
    });

    // Header title + Close [X] button
    let pad_x = 20.0 * s;
    let title_col = [0.96, 0.98, 1.0, 0.98 * op];
    push_text(
        &mut glyphs,
        atlas,
        "AURORA DIMENSIONS",
        layout.card_rect[0] + pad_x,
        layout.card_rect[1] + 15.0 * s,
        title_h,
        s,
        title_col,
    );

    let close_hover = rect_contains(layout.close_rect, ui.cursor_px);
    let close_bg = if close_hover {
        [0.24, 0.28, 0.36, 0.88 * op]
    } else {
        [0.14, 0.17, 0.23, 0.72 * op]
    };
    quads.push(UiQuadInstance {
        rect_px: layout.close_rect,
        color_a: close_bg,
        color_b: close_bg,
        border_color: [0.42, 0.48, 0.58, 0.45 * op],
        params: [6.0 * s, 1.0 * s, 0.0, 0.0],
    });
    let close_cx = (layout.close_rect[0] + layout.close_rect[2] - body_cw) * 0.5;
    let close_cy = (layout.close_rect[1] + layout.close_rect[3] - body_h) * 0.5;
    push_text(
        &mut glyphs,
        atlas,
        "X",
        close_cx,
        close_cy,
        body_h,
        s,
        title_col,
    );

    // Placement selector row: [BOTTOM] [TOP] [LEFT] [RIGHT]
    const PLACEMENT_ITEMS: [(Placement, &str); 4] = [
        (Placement::Bottom, "BOTTOM"),
        (Placement::Top, "TOP"),
        (Placement::Left, "LEFT"),
        (Placement::Right, "RIGHT"),
    ];
    for (idx, (p, label)) in PLACEMENT_ITEMS.iter().enumerate() {
        let rect = layout.placement_rects[idx];
        let active = *p == placement;
        let hover = rect_contains(rect, ui.cursor_px);
        let bg = if active {
            [
                vis.color_a[0] * 0.28 + 0.08,
                vis.color_a[1] * 0.28 + 0.12,
                vis.color_a[2] * 0.28 + 0.18,
                0.94 * op,
            ]
        } else if hover {
            [0.20, 0.25, 0.34, 0.92 * op]
        } else {
            [0.12, 0.15, 0.22, 0.85 * op]
        };
        let border = if active {
            accent_a
        } else {
            [0.44, 0.50, 0.60, 0.45 * op]
        };
        push_button(
            &mut quads,
            &mut glyphs,
            atlas,
            rect,
            label,
            s,
            13.0 * s,
            bg,
            border,
            title_col,
        );
    }

    // Slider 1: Horizontal/Span Width
    let width_pct = (width_scale * 100.0).round() as u32;
    let w_val_str = format!("{width_pct}%");
    let label_col = [0.90, 0.95, 1.0, 0.96 * op];
    let w_label_y = layout.width_track[1] - body_h - 6.0 * s;
    push_text(
        &mut glyphs,
        atlas,
        "HORIZONTAL WIDTH",
        layout.width_track[0],
        w_label_y,
        body_h,
        s,
        label_col,
    );
    let w_val_x = layout.width_track[2] - (w_val_str.chars().count() as f32) * body_cw;
    push_text(
        &mut glyphs,
        atlas,
        &w_val_str,
        w_val_x,
        w_label_y,
        body_h,
        s,
        crest,
    );

    let w_t = slider_t_from_value(width_scale, MIN_WIDTH_SCALE, MAX_WIDTH_SCALE);
    push_slider_quads(
        &mut quads,
        layout.width_track,
        w_t,
        s,
        op,
        accent_a,
        accent_b,
        ui.dragging == Some(SliderKind::Width) || rect_contains(layout.width_hit, ui.cursor_px),
    );

    // Slider 2: Vertical Height
    let height_pct = (height_scale * 100.0).round() as u32;
    let height_px = (140.0 * height_scale).round() as u32;
    let h_val_str = format!("{height_pct}% ({height_px}PX)");
    let h_label_y = layout.height_track[1] - body_h - 6.0 * s;
    push_text(
        &mut glyphs,
        atlas,
        "VERTICAL HEIGHT",
        layout.height_track[0],
        h_label_y,
        body_h,
        s,
        label_col,
    );
    let h_val_x = layout.height_track[2] - (h_val_str.chars().count() as f32) * body_cw;
    push_text(
        &mut glyphs,
        atlas,
        &h_val_str,
        h_val_x,
        h_label_y,
        body_h,
        s,
        crest,
    );

    let h_t = slider_t_from_value(height_scale, MIN_HEIGHT_SCALE, MAX_HEIGHT_SCALE);
    push_slider_quads(
        &mut quads,
        layout.height_track,
        h_t,
        s,
        op,
        accent_a,
        accent_b,
        ui.dragging == Some(SliderKind::Height) || rect_contains(layout.height_hit, ui.cursor_px),
    );

    // Slider 3: Atmospheric Glow
    let glow_pct = (glow_scale * 100.0).round() as u32;
    let g_val_str = if glow_pct == 0 {
        "OFF (0%)".to_string()
    } else {
        format!("{glow_pct}%")
    };
    let g_label_y = layout.glow_track[1] - body_h - 6.0 * s;
    push_text(
        &mut glyphs,
        atlas,
        "ATMOSPHERIC GLOW",
        layout.glow_track[0],
        g_label_y,
        body_h,
        s,
        label_col,
    );
    let g_val_x = layout.glow_track[2] - (g_val_str.chars().count() as f32) * body_cw;
    push_text(
        &mut glyphs,
        atlas,
        &g_val_str,
        g_val_x,
        g_label_y,
        body_h,
        s,
        crest,
    );

    let g_t = slider_t_from_value(glow_scale, MIN_GLOW_SCALE, MAX_GLOW_SCALE);
    push_slider_quads(
        &mut quads,
        layout.glow_track,
        g_t,
        s,
        op,
        accent_a,
        accent_b,
        ui.dragging == Some(SliderKind::Glow) || rect_contains(layout.glow_hit, ui.cursor_px),
    );

    // Bottom buttons: [RESET], [HUD: ON/OFF], [LEGEND], [DONE]
    let reset_hover = rect_contains(layout.reset_rect, ui.cursor_px);
    push_button(
        &mut quads,
        &mut glyphs,
        atlas,
        layout.reset_rect,
        "RESET",
        s,
        body_h,
        if reset_hover {
            [0.20, 0.25, 0.34, 0.92 * op]
        } else {
            [0.12, 0.15, 0.22, 0.85 * op]
        },
        [0.44, 0.50, 0.60, 0.50 * op],
        title_col,
    );

    let hud_label = if hud_enabled { "HUD: ON" } else { "HUD: OFF" };
    let hud_hover = rect_contains(layout.hud_rect, ui.cursor_px);
    push_button(
        &mut quads,
        &mut glyphs,
        atlas,
        layout.hud_rect,
        hud_label,
        s,
        body_h,
        if hud_enabled {
            [
                vis.color_a[0] * 0.25 + 0.08,
                vis.color_a[1] * 0.25 + 0.12,
                vis.color_a[2] * 0.25 + 0.18,
                0.92 * op,
            ]
        } else if hud_hover {
            [0.20, 0.25, 0.34, 0.92 * op]
        } else {
            [0.12, 0.15, 0.22, 0.85 * op]
        },
        if hud_enabled {
            accent_a
        } else {
            [0.44, 0.50, 0.60, 0.50 * op]
        },
        title_col,
    );

    let spec_hover = rect_contains(layout.spectrum_rect, ui.cursor_px);
    push_button(
        &mut quads,
        &mut glyphs,
        atlas,
        layout.spectrum_rect,
        "LEGEND",
        s,
        body_h,
        if spectrum_enabled {
            [
                vis.color_a[0] * 0.25 + 0.08,
                vis.color_a[1] * 0.25 + 0.12,
                vis.color_a[2] * 0.25 + 0.18,
                0.92 * op,
            ]
        } else if spec_hover {
            [0.20, 0.25, 0.34, 0.92 * op]
        } else {
            [0.12, 0.15, 0.22, 0.85 * op]
        },
        if spectrum_enabled {
            accent_a
        } else {
            [0.44, 0.50, 0.60, 0.50 * op]
        },
        title_col,
    );

    let done_hover = rect_contains(layout.done_rect, ui.cursor_px);
    let done_a = [
        vis.color_a[0] * (if done_hover { 0.42 } else { 0.30 }) + 0.08,
        vis.color_a[1] * (if done_hover { 0.42 } else { 0.30 }) + 0.12,
        vis.color_a[2] * (if done_hover { 0.42 } else { 0.30 }) + 0.18,
        0.95 * op,
    ];
    let done_b = [
        vis.color_b[0] * (if done_hover { 0.42 } else { 0.30 }) + 0.08,
        vis.color_b[1] * (if done_hover { 0.42 } else { 0.30 }) + 0.12,
        vis.color_b[2] * (if done_hover { 0.42 } else { 0.30 }) + 0.18,
        0.95 * op,
    ];
    quads.push(UiQuadInstance {
        rect_px: layout.done_rect,
        color_a: done_a,
        color_b: done_b,
        border_color: accent_b,
        params: [6.0 * s, 1.0 * s, 0.0, 0.0],
    });
    let done_tw = 4.0 * body_cw;
    let done_tx = (layout.done_rect[0] + layout.done_rect[2] - done_tw) * 0.5;
    let done_ty = (layout.done_rect[1] + layout.done_rect[3] - body_h) * 0.5;
    push_text(
        &mut glyphs,
        atlas,
        "DONE",
        done_tx,
        done_ty,
        body_h,
        s,
        title_col,
    );

    (quads, glyphs)
}

pub fn spectrum_card_rect(
    w_px: f32,
    h_px: f32,
    scale: f32,
    hud_opacity: f32,
    placement: Placement,
) -> [f32; 4] {
    let s = scale.max(1.0);
    let card_w = (338.0 * s).min(w_px - 24.0 * s).max(260.0 * s);
    let card_h = 196.0 * s;
    let bottom_pad = (32.0 * hud_opacity + 20.0) * s;
    let y1 = (h_px - bottom_pad).max(card_h + 8.0 * s);

    if placement == Placement::Right {
        let x0 = 28.0 * s;
        [x0, y1 - card_h, x0 + card_w, y1]
    } else {
        let x1 = (w_px - 28.0 * s).max(card_w + 12.0 * s);
        let x0 = (x1 - card_w).max(12.0 * s);
        [x0, y1 - card_h, x1, y1]
    }
}

pub fn build_spectrum_card_primitives(
    atlas: &FontAtlas,
    w_px: f32,
    h_px: f32,
    scale: f32,
    vis: &InterpolatedVisual,
    current_state: VisualState,
    placement: Placement,
    eff_op: f32,
) -> (Vec<UiQuadInstance>, Vec<GlyphInstance>) {
    let mut quads = Vec::with_capacity(16);
    let mut glyphs = Vec::with_capacity(320);
    let op = eff_op;
    if op <= 0.01 {
        return (quads, glyphs);
    }

    let s = scale.max(1.0);
    let [x0, y0, x1, y1] = spectrum_card_rect(w_px, h_px, s, vis.hud_opacity, placement);

    let card_bg = [0.048, 0.062, 0.100, 0.94 * op];
    let card_border = [0.27, 0.33, 0.44, 0.55 * op];
    quads.push(UiQuadInstance {
        rect_px: [x0, y0, x1, y1],
        color_a: card_bg,
        color_b: card_bg,
        border_color: card_border,
        params: [12.0 * s, 1.25 * s, 0.0, 0.0],
    });

    let title_h = 16.5 * s;
    let sub_h = 13.5 * s;
    let row_h = 14.5 * s;
    let pad_x = 20.0 * s;
    let title_col = [0.96, 0.98, 1.0, 0.98 * op];
    let sub_col = [0.70, 0.78, 0.90, 0.94 * op];

    push_text(
        &mut glyphs,
        atlas,
        "STATUS SPECTRUM",
        x0 + pad_x,
        y0 + 16.0 * s,
        title_h,
        s,
        title_col,
    );
    push_text(
        &mut glyphs,
        atlas,
        "Northern Light Colors",
        x0 + pad_x,
        y0 + 37.0 * s,
        sub_h,
        s,
        sub_col,
    );

    const ROWS: [(VisualState, [f32; 3], [f32; 3], [f32; 3], &str); 4] = [
        (
            VisualState::Idle,
            [0.0, 0.961, 0.627],
            [0.020, 0.588, 0.412],
            [0.655, 0.953, 0.816],
            "HEALTHY / IDLE",
        ),
        (
            VisualState::Active,
            [0.0, 0.961, 0.831],
            [0.0, 0.733, 0.976],
            [0.376, 0.647, 0.980],
            "PROCESSING / ACTIVE",
        ),
        (
            VisualState::Synthesis,
            [0.310, 0.275, 0.898],
            [0.925, 0.282, 0.600],
            [0.753, 0.518, 0.988],
            "MULTI-AGENT SYNTHESIS",
        ),
        (
            VisualState::Intervention,
            [0.976, 0.451, 0.086],
            [0.980, 0.800, 0.082],
            [0.996, 0.941, 0.541],
            "INTERVENTION REQUIRED",
        ),
    ];

    for (idx, (row_state, ca, cb, crest, label)) in ROWS.iter().enumerate() {
        let ry0 = y0 + 66.0 * s + (idx as f32) * 30.0 * s;
        let ry1 = ry0 + 24.0 * s;
        let is_active = *row_state == current_state;

        if is_active {
            let row_bg = [ca[0], ca[1], ca[2], 0.16 * op];
            let row_border = [crest[0], crest[1], crest[2], 0.42 * op];
            quads.push(UiQuadInstance {
                rect_px: [x0 + 12.0 * s, ry0, x1 - 12.0 * s, ry1],
                color_a: row_bg,
                color_b: row_bg,
                border_color: row_border,
                params: [6.0 * s, 1.0 * s, 0.0, 0.0],
            });
        }

        let px0 = x0 + pad_x;
        let px1 = px0 + 38.0 * s;
        let pill_h = 8.0 * s;
        let py0 = (ry0 + ry1 - pill_h) * 0.5;
        let py1 = py0 + pill_h;

        // Soft outer glow pill
        quads.push(UiQuadInstance {
            rect_px: [px0 - 3.0 * s, py0 - 3.0 * s, px1 + 3.0 * s, py1 + 3.0 * s],
            color_a: [ca[0], ca[1], ca[2], 0.28 * op],
            color_b: [cb[0], cb[1], cb[2], 0.28 * op],
            border_color: [0.0, 0.0, 0.0, 0.0],
            params: [7.0 * s, 0.0, 0.0, 0.0],
        });

        // Core gradient northern-light pill
        quads.push(UiQuadInstance {
            rect_px: [px0, py0, px1, py1],
            color_a: [ca[0], ca[1], ca[2], 0.96 * op],
            color_b: [cb[0], cb[1], cb[2], 0.96 * op],
            border_color: [crest[0], crest[1], crest[2], 0.65 * op],
            params: [4.0 * s, 0.8 * s, 0.0, 0.0],
        });

        let text_col = if is_active {
            [1.0, 1.0, 1.0, op]
        } else {
            [0.90, 0.95, 1.0, 0.94 * op]
        };
        let ty = (ry0 + ry1 - row_h) * 0.5;
        push_text(
            &mut glyphs,
            atlas,
            label,
            px1 + 14.0 * s,
            ty,
            row_h,
            s,
            text_col,
        );
    }

    (quads, glyphs)
}

fn push_slider_quads(
    quads: &mut Vec<UiQuadInstance>,
    track: [f32; 4],
    t: f32,
    s: f32,
    op: f32,
    accent_a: [f32; 4],
    accent_b: [f32; 4],
    active: bool,
) {
    let radius = (track[3] - track[1]) * 0.5;
    // Track background
    quads.push(UiQuadInstance {
        rect_px: track,
        color_a: [0.12, 0.15, 0.22, 0.95 * op],
        color_b: [0.12, 0.15, 0.22, 0.95 * op],
        border_color: [0.30, 0.36, 0.46, 0.45 * op],
        params: [radius, 1.0 * s, 0.0, 0.0],
    });

    // Active fill
    let thumb_x = track[0] + t * (track[2] - track[0]);
    let fill_x1 = thumb_x.max(track[0] + radius * 2.0).min(track[2]);
    quads.push(UiQuadInstance {
        rect_px: [track[0], track[1], fill_x1, track[3]],
        color_a: accent_a,
        color_b: accent_b,
        border_color: [0.0, 0.0, 0.0, 0.0],
        params: [radius, 0.0, 0.0, 0.0],
    });

    // Circular thumb knob
    let thumb_r = if active { 9.0 * s } else { 8.0 * s };
    let cy = (track[1] + track[3]) * 0.5;
    quads.push(UiQuadInstance {
        rect_px: [
            thumb_x - thumb_r,
            cy - thumb_r,
            thumb_x + thumb_r,
            cy + thumb_r,
        ],
        color_a: [0.95, 0.98, 1.0, op],
        color_b: [0.95, 0.98, 1.0, op],
        border_color: accent_b,
        params: [thumb_r, 2.0 * s, 0.0, 0.0],
    });
}

fn push_button(
    quads: &mut Vec<UiQuadInstance>,
    glyphs: &mut Vec<GlyphInstance>,
    atlas: &FontAtlas,
    rect: [f32; 4],
    label: &str,
    s: f32,
    line_h: f32,
    bg: [f32; 4],
    border: [f32; 4],
    text_col: [f32; 4],
) {
    quads.push(UiQuadInstance {
        rect_px: rect,
        color_a: bg,
        color_b: bg,
        border_color: border,
        params: [6.0 * s, 1.0 * s, 0.0, 0.0],
    });
    let cw = atlas.advance_for_height(line_h);
    let tw = (label.chars().count() as f32) * cw;
    let tx = (rect[0] + rect[2] - tw) * 0.5;
    let ty = (rect[1] + rect[3] - line_h) * 0.5;
    push_text(glyphs, atlas, label, tx, ty, line_h, s, text_col);
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Returns true only when the cursor lies inside the active aurora hardline contour
/// (from the top ribbon hardlines inward to the anchored screen bezel), or inside
/// the visible HUD/Status Spectrum widgets. Empty transparent headroom or faint mist
/// above the hardlines returns false.
#[allow(clippy::too_many_arguments)]
pub fn is_cursor_in_hide_zone(
    uv: [f32; 2],
    placement: Placement,
    width_scale: f32,
    height_scale: f32,
    wave_height: f32,
    hud_opacity: f32,
    spectrum_opacity: f32,
    currently_hovered: bool,
    w_px: f32,
    h_px: f32,
    scale: f32,
) -> bool {
    let (ux, uy) = (uv[0], uv[1]);
    if !(0.0..=1.0).contains(&ux) || !(0.0..=1.0).contains(&uy) {
        return false;
    }

    let s = scale.max(1.0);
    let screen_w = (w_px / s).max(1.0);
    let screen_h = (h_px / s).max(1.0);
    let cursor_px = [ux * w_px, (1.0 - uy) * h_px];
    let hyst_px = if currently_hovered { 4.0 } else { 0.0 };

    if spectrum_opacity > 0.05 {
        let spec_rect = spectrum_card_rect(w_px, h_px, scale, hud_opacity, placement);
        if rect_contains(spec_rect, cursor_px) {
            return true;
        }
    }

    let bottom_px = uy * screen_h;
    let hud_vis_px = if hud_opacity > 0.05 {
        let h = 32.0 * hud_opacity;
        if bottom_px <= h + hyst_px {
            return true;
        }
        h
    } else {
        0.0
    };

    let (along, away_px) = match placement {
        Placement::Bottom => (ux, bottom_px - hud_vis_px),
        Placement::Top => (ux, (1.0 - uy) * screen_h),
        Placement::Left => (1.0 - uy, ux * screen_w),
        Placement::Right => (1.0 - uy, (1.0 - ux) * screen_w),
    };

    let half_w = (width_scale * 0.5).max(0.06);
    let nx = (along - 0.5).abs() / half_w;
    let bell = (1.0 - nx * nx).clamp(0.0, 1.0);
    let screen_taper = smoothstep(0.0, 0.08, along) * smoothstep(1.0, 0.92, along);
    let horiz_env = bell.powf(1.75) * screen_taper;

    if horiz_env <= 0.025 {
        return false;
    }

    let hardline_logical_px = (140.0 * height_scale * (wave_height * horiz_env + 0.015)).max(6.0);
    away_px >= 0.0 && away_px <= hardline_logical_px + hyst_px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_mapping_and_hit_testing() {
        let layout = ConfigCardLayout::compute(1440.0, 900.0, 1.0);
        let mid_x = (layout.width_track[0] + layout.width_track[2]) * 0.5;
        let mid_y = (layout.width_track[1] + layout.width_track[3]) * 0.5;

        let mut ui = UiInteractionState::default();
        let mut store = AuroraStore::new(false, false, 20);
        store.config_open = true;

        let act = handle_mouse_press(&mut ui, &layout, &mut store, [mid_x, mid_y]);
        assert!(matches!(act, UiAction::UpdatedDimensions));
        assert_eq!(ui.dragging, Some(SliderKind::Width));
        assert!((store.width_scale - 0.575).abs() < 0.01);

        // Drag to far right -> 1.0
        assert!(handle_cursor_move(
            &mut ui,
            &layout,
            &mut store,
            [layout.width_track[2] + 50.0, mid_y]
        ));
        assert!((store.width_scale - 1.0).abs() < 1e-5);
        assert!(handle_mouse_release(&mut ui, &mut store));
        assert_eq!(ui.dragging, None);

        // Drag glow slider to far right -> 2.0 (200%), then far left -> 0.0 (0%)
        let g_mid_x = (layout.glow_track[0] + layout.glow_track[2]) * 0.5;
        let g_mid_y = (layout.glow_track[1] + layout.glow_track[3]) * 0.5;
        let g_act = handle_mouse_press(&mut ui, &layout, &mut store, [g_mid_x, g_mid_y]);
        assert!(matches!(g_act, UiAction::UpdatedDimensions));
        assert_eq!(ui.dragging, Some(SliderKind::Glow));
        assert!((store.glow_scale - 1.0).abs() < 0.02);

        assert!(handle_cursor_move(
            &mut ui,
            &layout,
            &mut store,
            [layout.glow_track[2] + 50.0, g_mid_y]
        ));
        assert!((store.glow_scale - MAX_GLOW_SCALE).abs() < 1e-5);

        assert!(handle_cursor_move(
            &mut ui,
            &layout,
            &mut store,
            [layout.glow_track[0] - 50.0, g_mid_y]
        ));
        assert!((store.glow_scale - MIN_GLOW_SCALE).abs() < 1e-5);
        assert!(handle_mouse_release(&mut ui, &mut store));

        // Click reset -> back to 0.70 width, 1.0 height, 1.0 glow
        let rx = (layout.reset_rect[0] + layout.reset_rect[2]) * 0.5;
        let ry = (layout.reset_rect[1] + layout.reset_rect[3]) * 0.5;
        let reset_act = handle_mouse_press(&mut ui, &layout, &mut store, [rx, ry]);
        assert!(matches!(reset_act, UiAction::UpdatedDimensions));
        assert!((store.width_scale - 0.70).abs() < 1e-5);
        assert!((store.glow_scale - 1.0).abs() < 1e-5);

        // Click Top placement pill -> updates store.placement
        let px = (layout.placement_rects[1][0] + layout.placement_rects[1][2]) * 0.5;
        let py = (layout.placement_rects[1][1] + layout.placement_rects[1][3]) * 0.5;
        let p_act = handle_mouse_press(&mut ui, &layout, &mut store, [px, py]);
        assert!(matches!(p_act, UiAction::ChangedPlacement));
        assert_eq!(store.placement, Placement::Top);

        // Click outside card -> closes config
        let close_act = handle_mouse_press(&mut ui, &layout, &mut store, [10.0, 10.0]);
        assert!(matches!(close_act, UiAction::Closed));
        assert!(!store.config_open);
    }

    #[test]
    fn spectrum_legend_button_and_card_primitives() {
        let layout = ConfigCardLayout::compute(1440.0, 900.0, 1.0);
        let mut ui = UiInteractionState::default();
        let mut store = AuroraStore::new(false, false, 20);
        store.config_open = true;
        assert!(!store.spectrum_enabled);

        let sx = (layout.spectrum_rect[0] + layout.spectrum_rect[2]) * 0.5;
        let sy = (layout.spectrum_rect[1] + layout.spectrum_rect[3]) * 0.5;
        let act = handle_mouse_press(&mut ui, &layout, &mut store, [sx, sy]);
        assert!(matches!(act, UiAction::ToggledSpectrum));
        assert!(store.spectrum_enabled);

        let atlas = FontAtlas::build();
        let target = store.resolve_visual(std::time::Instant::now());
        let vis = InterpolatedVisual::from_target(&target, false, true, 0.70, 1.0, 1.0, false);
        let (quads, glyphs) = build_spectrum_card_primitives(
            &atlas,
            1440.0,
            900.0,
            1.0,
            &vis,
            VisualState::Active,
            Placement::Bottom,
            1.0,
        );
        assert!(quads.len() >= 10);
        assert!(glyphs.len() > 80);
    }

    #[test]
    fn hardline_hover_hide_contours_to_top_hardlines_across_all_edges() {
        // Bottom placement, 1440x900, width=0.50, height=1.0, wave_height=0.54 -> center hardline ~78px / 900 = 0.086
        assert!(is_cursor_in_hide_zone(
            [0.5, 0.05],
            Placement::Bottom,
            0.50,
            1.0,
            0.54,
            0.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
        // Above hardline (e.g. 16% from bottom = 144px) -> NOT hidden
        assert!(!is_cursor_in_hide_zone(
            [0.5, 0.16],
            Placement::Bottom,
            0.50,
            1.0,
            0.54,
            0.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
        // Outside configured width_scale (0.50 => span 0.25..0.75) near bottom bezel -> NOT hidden
        assert!(!is_cursor_in_hide_zone(
            [0.10, 0.02],
            Placement::Bottom,
            0.50,
            1.0,
            0.54,
            0.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
        // Top placement: bezel at uy=1.0, always-bottom HUD active -> top wave hidden near top, bottom HUD hidden near bottom
        assert!(is_cursor_in_hide_zone(
            [0.5, 0.96],
            Placement::Top,
            0.70,
            1.0,
            0.54,
            1.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
        assert!(is_cursor_in_hide_zone(
            [0.5, 0.015],
            Placement::Top,
            0.70,
            1.0,
            0.54,
            1.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
        assert!(!is_cursor_in_hide_zone(
            [0.5, 0.10],
            Placement::Top,
            0.70,
            1.0,
            0.54,
            1.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
        // Left placement: bezel at ux=0.0, always-bottom HUD also works at bottom
        assert!(is_cursor_in_hide_zone(
            [0.03, 0.5],
            Placement::Left,
            0.70,
            1.0,
            0.54,
            1.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
        assert!(is_cursor_in_hide_zone(
            [0.50, 0.015],
            Placement::Left,
            0.70,
            1.0,
            0.54,
            1.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
        assert!(!is_cursor_in_hide_zone(
            [0.50, 0.50],
            Placement::Left,
            0.70,
            1.0,
            0.54,
            1.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
        // Right placement: bezel at ux=1.0
        assert!(is_cursor_in_hide_zone(
            [0.97, 0.5],
            Placement::Right,
            0.70,
            1.0,
            0.54,
            1.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
        assert!(is_cursor_in_hide_zone(
            [0.50, 0.015],
            Placement::Right,
            0.70,
            1.0,
            0.54,
            1.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
        assert!(!is_cursor_in_hide_zone(
            [0.50, 0.50],
            Placement::Right,
            0.70,
            1.0,
            0.54,
            1.0,
            0.0,
            false,
            1440.0,
            900.0,
            1.0
        ));
    }
}
