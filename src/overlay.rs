use crate::config::Placement;
use crate::platform;
use crate::renderer::{AuroraRenderer, InterpolatedVisual, ViewportGeometry};
use crate::state::AuroraStore;
use crate::tray::{self, TrayHandle};
use crate::ui::{self, ConfigCardLayout, UiAction, UiInteractionState};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::monitor::MonitorHandle;
use winit::window::{Window, WindowAttributes, WindowId, WindowLevel};

#[derive(Debug, Clone, Copy)]
pub enum UserWakeup {
    Redraw,
    ToggleConfig,
    ToggleSpectrum,
    SetPlacement(Placement),
    ToggleHud,
    ToggleDemo,
    Quit,
}

pub fn run_overlay(
    store: Arc<Mutex<AuroraStore>>,
    monitor_idx: Option<usize>,
    shutdown: Arc<AtomicBool>,
    proxy_cell: Arc<Mutex<Option<EventLoopProxy<UserWakeup>>>>,
) -> Result<(), String> {
    let event_loop = EventLoop::<UserWakeup>::with_user_event()
        .build()
        .map_err(|e| format!("failed to create event loop: {e}"))?;

    let proxy = event_loop.create_proxy();
    if let Ok(mut guard) = proxy_cell.lock() {
        *guard = Some(proxy.clone());
    }

    let initial_placement = store
        .lock()
        .map(|g| g.placement)
        .unwrap_or(Placement::Bottom);
    let mut app = OverlayApp {
        store,
        monitor_idx,
        shutdown,
        proxy,
        tray: None,
        window: None,
        renderer: None,
        vis: None,
        ui_state: UiInteractionState::default(),
        passthrough_active: true,
        current_placement: initial_placement,
        is_hovered: false,
        last_frame: Instant::now(),
        next_frame_at: Instant::now(),
        last_topmost_check: Instant::now(),
        scale_factor: 1.0,
        mon_pos_px: PhysicalPosition::new(0, 0),
        mon_size_px: PhysicalSize::new(1440, 900),
        current_subrect: [0.0, 0.0, 1440.0, 900.0],
        win_offset_px: [0.0, 0.0],
        uv_rect: [0.0, 0.0, 1.0, 1.0],
    };

    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("event loop exited with error: {e}"))
}

struct OverlayApp {
    store: Arc<Mutex<AuroraStore>>,
    monitor_idx: Option<usize>,
    shutdown: Arc<AtomicBool>,
    proxy: EventLoopProxy<UserWakeup>,
    tray: Option<TrayHandle>,
    window: Option<Arc<Window>>,
    renderer: Option<AuroraRenderer>,
    vis: Option<InterpolatedVisual>,
    ui_state: UiInteractionState,
    passthrough_active: bool,
    current_placement: Placement,
    is_hovered: bool,
    last_frame: Instant,
    next_frame_at: Instant,
    last_topmost_check: Instant,
    scale_factor: f64,
    mon_pos_px: PhysicalPosition<i32>,
    mon_size_px: PhysicalSize<u32>,
    current_subrect: [f64; 4],
    win_offset_px: [f32; 2],
    uv_rect: [f32; 4],
}

fn quantize_up_05(val: f32) -> f32 {
    ((val * 20.0).ceil() / 20.0).clamp(0.15, 2.0)
}

fn quantize_glow_up_05(val: f32) -> f32 {
    ((val * 20.0).ceil() / 20.0).clamp(0.0, 2.0)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_subwindow_logical_rect(
    mon_w: f64,
    mon_h: f64,
    placement: Placement,
    width_scale: f32,
    height_scale: f32,
    glow_scale: f32,
    show_hud: bool,
    show_spectrum: bool,
    show_config: bool,
) -> [f64; 4] {
    let mw = mon_w.max(320.0);
    let mh = mon_h.max(320.0);

    let (eff_w_scale, eff_h_scale, eff_glow_scale) = if show_config {
        (1.0_f32, 2.0_f32, 2.0_f32)
    } else {
        (
            quantize_up_05(width_scale),
            quantize_up_05(height_scale),
            quantize_glow_up_05(glow_scale),
        )
    };

    let perp_limit = match placement {
        Placement::Bottom | Placement::Top => (mh - 64.0).max(48.0),
        Placement::Left | Placement::Right => (mw - 64.0).max(48.0),
    };
    let hud_extra = if show_hud && placement == Placement::Bottom {
        36.0
    } else {
        0.0
    };
    let max_y_reach = 1.65 + 1.45 * (eff_glow_scale as f64);
    let reach = ((140.0 * (eff_h_scale.max(0.20) as f64) * max_y_reach) + hud_extra + 12.0)
        .clamp(48.0, perp_limit);
    let half_w = ((eff_w_scale as f64) * 0.5).max(0.06);
    let a0 = (0.5 - half_w - 0.04).clamp(0.0, 1.0);
    let a1 = (0.5 + half_w + 0.04).clamp(0.0, 1.0);

    let mut rect = match placement {
        Placement::Bottom => [a0 * mw, mh - reach, a1 * mw, mh],
        Placement::Top => [a0 * mw, 0.0, a1 * mw, reach],
        Placement::Left => [0.0, a0 * mh, reach, a1 * mh],
        Placement::Right => [mw - reach, a0 * mh, mw, a1 * mh],
    };

    let union_rect = |acc: &mut [f64; 4], other: [f64; 4]| {
        acc[0] = acc[0].min(other[0]).clamp(0.0, mw);
        acc[1] = acc[1].min(other[1]).clamp(0.0, mh);
        acc[2] = acc[2].max(other[2]).clamp(0.0, mw);
        acc[3] = acc[3].max(other[3]).clamp(0.0, mh);
    };

    if show_hud {
        union_rect(&mut rect, [0.0, (mh - 40.0).max(0.0), mw, mh]);
    }
    if show_spectrum {
        let sr = ui::spectrum_card_rect(
            mw as f32,
            mh as f32,
            1.0,
            if show_hud { 1.0 } else { 0.0 },
            placement,
        );
        union_rect(
            &mut rect,
            [
                (sr[0] as f64 - 10.0).max(0.0),
                (sr[1] as f64 - 10.0).max(0.0),
                (sr[2] as f64 + 10.0).min(mw),
                (sr[3] as f64 + 10.0).min(mh),
            ],
        );
    }
    if show_config {
        let cr = ConfigCardLayout::compute(mw as f32, mh as f32, 1.0).card_rect;
        union_rect(
            &mut rect,
            [
                (cr[0] as f64 - 12.0).max(0.0),
                (cr[1] as f64 - 12.0).max(0.0),
                (cr[2] as f64 + 12.0).min(mw),
                (cr[3] as f64 + 12.0).min(mh),
            ],
        );
    }

    // Hard anti-fullscreen invariant: never let the overlay cover 100% of the display bounds
    if (rect[2] - rect[0]) >= mw - 8.0 && (rect[3] - rect[1]) >= mh - 8.0 {
        match placement {
            Placement::Bottom => rect[1] = rect[1].max(48.0),
            Placement::Top => rect[3] = rect[3].min(mh - 48.0),
            Placement::Left => rect[2] = rect[2].min(mw - 48.0),
            Placement::Right => rect[0] = rect[0].max(48.0),
        }
    }

    rect
}

pub(crate) fn subrect_to_metrics(
    mon_w: f64,
    mon_h: f64,
    scale: f64,
    rect: [f64; 4],
) -> (i32, i32, u32, u32, [f32; 4]) {
    let mw = mon_w.max(1.0);
    let mh = mon_h.max(1.0);
    let s = scale.max(0.5);
    let off_x = (rect[0] * s).round() as i32;
    let off_y = (rect[1] * s).round() as i32;
    let win_w = (((rect[2] - rect[0]) * s).round() as u32).max(32);
    let win_h = (((rect[3] - rect[1]) * s).round() as u32).max(32);
    let uv_rect = [
        (rect[0] / mw) as f32,
        (1.0 - rect[3] / mh) as f32,
        (rect[2] / mw) as f32,
        (1.0 - rect[1] / mh) as f32,
    ];
    (off_x, off_y, win_w, win_h, uv_rect)
}

fn subrect_changed(a: [f64; 4], b: [f64; 4]) -> bool {
    (a[0] - b[0]).abs() > 0.5
        || (a[1] - b[1]).abs() > 0.5
        || (a[2] - b[2]).abs() > 0.5
        || (a[3] - b[3]).abs() > 0.5
}

fn compute_window_geometry(
    monitor: Option<&MonitorHandle>,
) -> (PhysicalPosition<i32>, PhysicalSize<u32>, f64) {
    if let Some(mon) = monitor {
        let s = mon.scale_factor();
        let mp = mon.position();
        let ms = mon.size();
        (
            mp,
            PhysicalSize::new(ms.width.max(320), ms.height.max(320)),
            s,
        )
    } else {
        (
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(1440, 900),
            1.0,
        )
    }
}

impl ApplicationHandler<UserWakeup> for OverlayApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        platform::init_app_policy();
        if self.tray.is_none() {
            self.tray = tray::setup_tray(self.proxy.clone());
        }

        let (
            placement,
            width_scale,
            height_scale,
            glow_scale,
            hud_enabled,
            spectrum_enabled,
            config_open,
        ) = {
            let g = self.store.lock().unwrap();
            (
                g.placement,
                g.width_scale,
                g.height_scale,
                g.glow_scale,
                g.hud_enabled,
                g.spectrum_enabled,
                g.config_open,
            )
        };
        self.current_placement = placement;

        let monitor = self
            .monitor_idx
            .and_then(|idx| event_loop.available_monitors().nth(idx))
            .or_else(|| event_loop.primary_monitor())
            .or_else(|| event_loop.available_monitors().next());

        let (pos, size, scale) = compute_window_geometry(monitor.as_ref());
        self.scale_factor = scale;
        self.mon_pos_px = pos;
        self.mon_size_px = size;

        let inv_scale = 1.0 / scale.max(0.5);
        let mon_w = (size.width as f64) * inv_scale;
        let mon_h = (size.height as f64) * inv_scale;
        let subrect = compute_subwindow_logical_rect(
            mon_w,
            mon_h,
            placement,
            width_scale,
            height_scale,
            glow_scale,
            hud_enabled,
            spectrum_enabled,
            config_open,
        );
        let (off_x, off_y, win_w, win_h, uv_rect) =
            subrect_to_metrics(mon_w, mon_h, scale, subrect);
        let win_pos = PhysicalPosition::new(pos.x + off_x, pos.y + off_y);
        let win_size = PhysicalSize::new(win_w, win_h);

        let attrs = platform::configure_window_attributes(
            WindowAttributes::default()
                .with_title("Aurora")
                .with_decorations(false)
                .with_transparent(true)
                .with_resizable(false)
                .with_window_level(WindowLevel::AlwaysOnTop)
                .with_inner_size(win_size)
                .with_position(win_pos),
        );

        let win = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("aurora: failed to create overlay window: {e}");
                event_loop.exit();
                return;
            }
        };

        // Associate window with monitor first, then set NSStatusWindowLevel and edge-fitted frame
        win.set_outer_position(win_pos);
        platform::configure_overlay_window(&win, subrect);

        match AuroraRenderer::new(Arc::clone(&win)) {
            Ok(r) => {
                let target = {
                    let g = self.store.lock().unwrap();
                    g.resolve_visual(Instant::now())
                };
                self.passthrough_active = !config_open;
                platform::set_window_passthrough(&win, self.passthrough_active);
                self.current_subrect = subrect;
                self.win_offset_px = [off_x as f32, off_y as f32];
                self.uv_rect = uv_rect;
                self.vis = Some(InterpolatedVisual::from_target(
                    &target,
                    hud_enabled,
                    spectrum_enabled,
                    width_scale,
                    height_scale,
                    glow_scale,
                    config_open,
                ));
                self.renderer = Some(r);
                self.window = Some(win);
            }
            Err(e) => {
                eprintln!("aurora: renderer init failed: {e}");
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserWakeup) {
        match event {
            UserWakeup::Redraw => {}
            UserWakeup::ToggleConfig => {
                if let Ok(mut g) = self.store.lock() {
                    g.config_open = !g.config_open;
                    g.last_activity_at = Instant::now();
                }
            }
            UserWakeup::ToggleSpectrum => {
                if let Ok(mut g) = self.store.lock() {
                    g.spectrum_enabled = !g.spectrum_enabled;
                    g.save_config();
                }
            }
            UserWakeup::SetPlacement(p) => {
                if let Ok(mut g) = self.store.lock() {
                    g.placement = p;
                    g.last_activity_at = Instant::now();
                    g.save_config();
                }
                self.is_hovered = false;
            }
            UserWakeup::ToggleHud => {
                if let Ok(mut g) = self.store.lock() {
                    g.hud_enabled = !g.hud_enabled;
                    g.save_config();
                }
            }
            UserWakeup::ToggleDemo => {
                if let Ok(mut g) = self.store.lock() {
                    g.demo_mode = !g.demo_mode;
                    g.demo_started_at = Instant::now();
                }
            }
            UserWakeup::Quit => {
                self.shutdown.store(true, Ordering::Relaxed);
                event_loop.exit();
                return;
            }
        }
        self.next_frame_at = Instant::now();
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.shutdown.store(true, Ordering::Relaxed);
                event_loop.exit();
            }
            WindowEvent::Resized(new_size) => {
                if let Some(r) = &mut self.renderer {
                    r.resize(new_size.width, new_size.height);
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_factor = scale_factor;
            }
            WindowEvent::Focused(false) | WindowEvent::Occluded(true) => {
                if let Some(w) = &self.window {
                    platform::maintain_topmost(w);
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let pos = [
                    position.x as f32 + self.win_offset_px[0],
                    position.y as f32 + self.win_offset_px[1],
                ];
                let mut g = self.store.lock().unwrap();
                if g.config_open {
                    if let Some(w) = &self.window {
                        let layout = ConfigCardLayout::compute(
                            self.mon_size_px.width as f32,
                            self.mon_size_px.height as f32,
                            self.scale_factor as f32,
                        );
                        ui::handle_cursor_move(&mut self.ui_state, &layout, &mut g, pos);
                        w.request_redraw();
                    }
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                let mut g = self.store.lock().unwrap();
                if g.config_open {
                    if let Some(w) = &self.window {
                        match state {
                            ElementState::Pressed => {
                                let layout = ConfigCardLayout::compute(
                                    self.mon_size_px.width as f32,
                                    self.mon_size_px.height as f32,
                                    self.scale_factor as f32,
                                );
                                let pos_px = self.ui_state.cursor_px;
                                let act = ui::handle_mouse_press(
                                    &mut self.ui_state,
                                    &layout,
                                    &mut g,
                                    pos_px,
                                );
                                if matches!(act, UiAction::Closed) {
                                    self.passthrough_active = true;
                                    platform::set_window_passthrough(w, true);
                                }
                            }
                            ElementState::Released => {
                                ui::handle_mouse_release(&mut self.ui_state, &mut g);
                            }
                        }
                        w.request_redraw();
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed
                    && event.logical_key == Key::Named(NamedKey::Escape)
                {
                    let mut g = self.store.lock().unwrap();
                    if g.config_open {
                        g.config_open = false;
                        g.save_config();
                        if let Some(w) = &self.window {
                            self.passthrough_active = true;
                            platform::set_window_passthrough(w, true);
                            w.request_redraw();
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt = now
                    .saturating_duration_since(self.last_frame)
                    .as_secs_f32()
                    .clamp(0.001, 0.1);
                self.last_frame = now;

                let (
                    target,
                    pulse_energy,
                    hud_enabled,
                    spectrum_enabled,
                    placement,
                    width_scale,
                    height_scale,
                    glow_scale,
                    config_open,
                    snap,
                    quit,
                ) = {
                    let mut g = self.store.lock().unwrap();
                    g.step_decay(dt, now);
                    let target = g.resolve_visual(now);
                    let pulse = g.pulse_energy;
                    let hud = g.hud_enabled;
                    let spectrum = g.spectrum_enabled;
                    let pl = g.placement;
                    let ws = g.width_scale;
                    let hs = g.height_scale;
                    let gs = g.glow_scale;
                    let cfg_open = g.config_open;
                    let snap = g.snapshot(now);
                    let quit = g.quit_requested;
                    (
                        target, pulse, hud, spectrum, pl, ws, hs, gs, cfg_open, snap, quit,
                    )
                };

                if quit {
                    self.shutdown.store(true, Ordering::Relaxed);
                    event_loop.exit();
                    return;
                }

                if let (Some(r), Some(vis), Some(w)) =
                    (&mut self.renderer, &mut self.vis, &self.window)
                {
                    if placement != self.current_placement {
                        self.current_placement = placement;
                        self.is_hovered = false;
                    }

                    if self.passthrough_active == config_open {
                        self.passthrough_active = !config_open;
                        platform::set_window_passthrough(w, self.passthrough_active);
                    }

                    if now.saturating_duration_since(self.last_topmost_check)
                        >= Duration::from_millis(120)
                    {
                        self.last_topmost_check = now;
                        platform::maintain_topmost(w);
                    }

                    let show_hud = hud_enabled || vis.hud_opacity > 0.015;
                    let show_spectrum = spectrum_enabled || vis.spectrum_opacity > 0.015;
                    let show_config = config_open || vis.config_opacity > 0.015;
                    let inv_scale = 1.0 / self.scale_factor.max(0.5);
                    let mon_w = (self.mon_size_px.width as f64) * inv_scale;
                    let mon_h = (self.mon_size_px.height as f64) * inv_scale;
                    let desired_subrect = compute_subwindow_logical_rect(
                        mon_w,
                        mon_h,
                        placement,
                        width_scale,
                        height_scale,
                        glow_scale,
                        show_hud,
                        show_spectrum,
                        show_config,
                    );
                    if subrect_changed(self.current_subrect, desired_subrect) {
                        let (off_x, off_y, win_w, win_h, uv_rect) =
                            subrect_to_metrics(mon_w, mon_h, self.scale_factor, desired_subrect);
                        self.current_subrect = desired_subrect;
                        self.win_offset_px = [off_x as f32, off_y as f32];
                        self.uv_rect = uv_rect;
                        platform::apply_window_subrect(
                            w,
                            self.mon_pos_px,
                            self.scale_factor,
                            desired_subrect,
                        );
                        r.resize(win_w, win_h);
                    }

                    let mon_w_px = self.mon_size_px.width as f32;
                    let mon_h_px = self.mon_size_px.height as f32;
                    self.is_hovered = if config_open {
                        false
                    } else if let Some(uv) =
                        platform::cursor_screen_uv(w, self.mon_pos_px, self.mon_size_px)
                    {
                        ui::is_cursor_in_hide_zone(
                            uv,
                            placement,
                            vis.width_scale,
                            vis.height_scale,
                            vis.wave_height,
                            vis.hud_opacity,
                            vis.spectrum_opacity,
                            self.is_hovered,
                            mon_w_px,
                            mon_h_px,
                            self.scale_factor as f32,
                        )
                    } else {
                        false
                    };

                    vis.step(
                        dt,
                        &target,
                        pulse_energy,
                        hud_enabled,
                        spectrum_enabled,
                        width_scale,
                        height_scale,
                        glow_scale,
                        config_open,
                        self.is_hovered,
                    );
                    let vp = ViewportGeometry {
                        mon_w_px,
                        mon_h_px,
                        win_off_x_px: self.win_offset_px[0],
                        win_off_y_px: self.win_offset_px[1],
                        uv_rect: self.uv_rect,
                    };
                    match r.render(
                        vis,
                        &snap,
                        &self.ui_state,
                        width_scale,
                        height_scale,
                        glow_scale,
                        self.scale_factor,
                        vp,
                    ) {
                        Ok(()) => {}
                        Err(wgpu::SurfaceError::Lost) => {
                            let s = w.inner_size();
                            r.resize(s.width, s.height);
                        }
                        Err(wgpu::SurfaceError::OutOfMemory) => {
                            self.shutdown.store(true, Ordering::Relaxed);
                            event_loop.exit();
                        }
                        Err(_) => {}
                    }

                    // Adaptive pacing: 15fps when settled in 2px dimmed idle shimmer, else 60fps
                    let interval = if vis.is_settled_dimmed_idle(&target, config_open) {
                        Duration::from_millis(66)
                    } else {
                        Duration::from_millis(16)
                    };
                    self.next_frame_at = now + interval;
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.shutdown.load(Ordering::Relaxed) {
            event_loop.exit();
            return;
        }
        let now = Instant::now();
        if now >= self.next_frame_at {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            self.next_frame_at = now + Duration::from_millis(16);
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_frame_at));
    }
}

#[cfg(test)]
mod tests {
    use super::platform::MACOS_OVERLAY_COLLECTION_BEHAVIOR;
    use super::{compute_subwindow_logical_rect, subrect_to_metrics};
    use crate::config::Placement;

    #[test]
    fn subwindow_is_compact_edge_strip_and_never_fullscreen() {
        let (mon_w, mon_h) = (1512.0, 982.0);
        let right = compute_subwindow_logical_rect(
            mon_w,
            mon_h,
            Placement::Right,
            0.635,
            0.239,
            1.0,
            false,
            false,
            false,
        );
        assert!((right[2] - mon_w).abs() < 1e-6);
        assert!(right[2] - right[0] < 140.0);

        for placement in [
            Placement::Bottom,
            Placement::Top,
            Placement::Left,
            Placement::Right,
        ] {
            for glow_scale in [0.0, 1.0, 2.0] {
                for show_hud in [false, true] {
                    for show_spectrum in [false, true] {
                        for show_config in [false, true] {
                            let r = compute_subwindow_logical_rect(
                                mon_w,
                                mon_h,
                                placement,
                                1.0,
                                2.0,
                                glow_scale,
                                show_hud,
                                show_spectrum,
                                show_config,
                            );
                            assert!(r[0] >= 0.0 && r[2] <= mon_w && r[2] > r[0]);
                            assert!(r[1] >= 0.0 && r[3] <= mon_h && r[3] > r[1]);
                            let covers_all =
                                (r[2] - r[0]) >= mon_w - 8.0 && (r[3] - r[1]) >= mon_h - 8.0;
                            assert!(
                                !covers_all,
                                "subwindow covered full display for {placement:?} glow={glow_scale} hud={show_hud} spec={show_spectrum} cfg={show_config}: {r:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn subrect_metrics_map_anchored_bezel_uv_edges() {
        let (mon_w, mon_h) = (1512.0, 982.0);
        let bottom = compute_subwindow_logical_rect(
            mon_w,
            mon_h,
            Placement::Bottom,
            0.70,
            1.0,
            1.0,
            false,
            false,
            false,
        );
        let (_, _, _, _, uv_bot) = subrect_to_metrics(mon_w, mon_h, 2.0, bottom);
        assert!((uv_bot[1] - 0.0).abs() < 1e-5);
        assert!(uv_bot[3] < 0.9);

        let top = compute_subwindow_logical_rect(
            mon_w,
            mon_h,
            Placement::Top,
            0.70,
            1.0,
            1.0,
            false,
            false,
            false,
        );
        let (_, _, _, _, uv_top) = subrect_to_metrics(mon_w, mon_h, 2.0, top);
        assert!((uv_top[3] - 1.0).abs() < 1e-5);
        assert!(uv_top[1] > 0.1);
    }

    #[test]
    fn macos_overlay_uses_transient_without_stationary_or_mutually_exclusive_bits() {
        const CAN_JOIN_ALL_SPACES: usize = 1 << 0;
        const MANAGED: usize = 1 << 2;
        const TRANSIENT: usize = 1 << 3;
        const STATIONARY: usize = 1 << 4;
        const PARTICIPATES_IN_CYCLE: usize = 1 << 5;
        const IGNORES_CYCLE: usize = 1 << 6;
        const FULL_SCREEN_PRIMARY: usize = 1 << 7;
        const FULL_SCREEN_AUXILIARY: usize = 1 << 8;
        const FULL_SCREEN_NONE: usize = 1 << 9;
        const FULL_SCREEN_ALLOWS_TILING: usize = 1 << 11;
        const FULL_SCREEN_DISALLOWS_TILING: usize = 1 << 12;

        assert_ne!(MACOS_OVERLAY_COLLECTION_BEHAVIOR & CAN_JOIN_ALL_SPACES, 0);
        assert_ne!(MACOS_OVERLAY_COLLECTION_BEHAVIOR & TRANSIENT, 0);
        assert_ne!(MACOS_OVERLAY_COLLECTION_BEHAVIOR & IGNORES_CYCLE, 0);
        assert_ne!(MACOS_OVERLAY_COLLECTION_BEHAVIOR & FULL_SCREEN_AUXILIARY, 0);
        assert_ne!(
            MACOS_OVERLAY_COLLECTION_BEHAVIOR & FULL_SCREEN_DISALLOWS_TILING,
            0
        );

        assert_eq!(MACOS_OVERLAY_COLLECTION_BEHAVIOR & MANAGED, 0);
        assert_eq!(MACOS_OVERLAY_COLLECTION_BEHAVIOR & STATIONARY, 0);
        assert_eq!(MACOS_OVERLAY_COLLECTION_BEHAVIOR & PARTICIPATES_IN_CYCLE, 0);
        assert_eq!(MACOS_OVERLAY_COLLECTION_BEHAVIOR & FULL_SCREEN_PRIMARY, 0);
        assert_eq!(MACOS_OVERLAY_COLLECTION_BEHAVIOR & FULL_SCREEN_NONE, 0);
        assert_eq!(
            MACOS_OVERLAY_COLLECTION_BEHAVIOR & FULL_SCREEN_ALLOWS_TILING,
            0
        );
    }
}
