use crate::config::Placement;
use crate::renderer::{AuroraRenderer, InterpolatedVisual, ViewportGeometry};
use crate::state::AuroraStore;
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

    #[cfg(target_os = "macos")]
    let _tray = setup_macos_tray(proxy.clone());

    let initial_placement = store
        .lock()
        .map(|g| g.placement)
        .unwrap_or(Placement::Bottom);
    let mut app = OverlayApp {
        store,
        monitor_idx,
        shutdown,
        window: None,
        renderer: None,
        vis: None,
        ui_state: UiInteractionState::default(),
        passthrough_active: true,
        current_placement: initial_placement,
        is_hovered: false,
        last_frame: Instant::now(),
        next_frame_at: Instant::now(),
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
    window: Option<Arc<Window>>,
    renderer: Option<AuroraRenderer>,
    vis: Option<InterpolatedVisual>,
    ui_state: UiInteractionState,
    passthrough_active: bool,
    current_placement: Placement,
    is_hovered: bool,
    last_frame: Instant,
    next_frame_at: Instant,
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

        #[cfg(target_os = "macos")]
        platform::macos_set_accessory_app();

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

        let attrs = WindowAttributes::default()
            .with_title("Aurora")
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_inner_size(win_size)
            .with_position(win_pos);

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

#[cfg(target_os = "macos")]
fn setup_macos_tray(proxy: EventLoopProxy<UserWakeup>) -> Option<tray_icon::TrayIcon> {
    use muda::{Menu, MenuEvent, MenuItem, Submenu};
    use tray_icon::{Icon, TrayIconBuilder};

    let menu = Menu::new();
    let config_item = MenuItem::new("Configure Size & Glow...", true, None);
    let p_bottom = MenuItem::new("Bottom", true, None);
    let p_top = MenuItem::new("Top", true, None);
    let p_left = MenuItem::new("Left", true, None);
    let p_right = MenuItem::new("Right", true, None);
    let placement_sub =
        Submenu::with_items("Placement", true, &[&p_bottom, &p_top, &p_left, &p_right]).ok()?;
    let spectrum_item = MenuItem::new("Toggle Status Spectrum", true, None);
    let toggle_hud = MenuItem::new("Toggle HUD Bar", true, None);
    let toggle_demo = MenuItem::new("Toggle Demo Mode", true, None);
    let quit_item = MenuItem::new("Quit Aurora", true, None);
    let config_id = config_item.id().clone();
    let p_bottom_id = p_bottom.id().clone();
    let p_top_id = p_top.id().clone();
    let p_left_id = p_left.id().clone();
    let p_right_id = p_right.id().clone();
    let spectrum_id = spectrum_item.id().clone();
    let hud_id = toggle_hud.id().clone();
    let demo_id = toggle_demo.id().clone();
    let quit_id = quit_item.id().clone();

    let _ = menu.append(&config_item);
    let _ = menu.append(&placement_sub);
    let _ = menu.append(&spectrum_item);
    let _ = menu.append(&toggle_hud);
    let _ = menu.append(&toggle_demo);
    let _ = menu.append(&quit_item);

    // 16x16 procedural northern-lights arc icon
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for y in 0..16u32 {
        for x in 0..16u32 {
            let idx = ((y * 16 + x) * 4) as usize;
            let fx = (x as f32) / 15.0;
            let fy = 1.0 - (y as f32) / 15.0;
            let curve = 0.25 + 0.45 * (-(fx - 0.5).powi(2) * 8.0).exp();
            let dist = (fy - curve).abs();
            let a = (1.0 - (dist / 0.28)).clamp(0.0, 1.0);
            if a > 0.05 {
                rgba[idx] = (0.0 + fx * 120.0) as u8;
                rgba[idx + 1] = 235;
                rgba[idx + 2] = (160.0 + fx * 90.0) as u8;
                rgba[idx + 3] = (a * 255.0) as u8;
            }
        }
    }

    let icon = Icon::from_rgba(rgba, 16, 16).ok()?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Aurora Agent Status")
        .with_icon(icon)
        .build()
        .ok()?;

    std::thread::Builder::new()
        .name("aurora-tray-menu".into())
        .spawn(move || {
            let rx = MenuEvent::receiver();
            while let Ok(ev) = rx.recv() {
                if ev.id == config_id {
                    let _ = proxy.send_event(UserWakeup::ToggleConfig);
                } else if ev.id == p_bottom_id {
                    let _ = proxy.send_event(UserWakeup::SetPlacement(Placement::Bottom));
                } else if ev.id == p_top_id {
                    let _ = proxy.send_event(UserWakeup::SetPlacement(Placement::Top));
                } else if ev.id == p_left_id {
                    let _ = proxy.send_event(UserWakeup::SetPlacement(Placement::Left));
                } else if ev.id == p_right_id {
                    let _ = proxy.send_event(UserWakeup::SetPlacement(Placement::Right));
                } else if ev.id == spectrum_id {
                    let _ = proxy.send_event(UserWakeup::ToggleSpectrum);
                } else if ev.id == hud_id {
                    let _ = proxy.send_event(UserWakeup::ToggleHud);
                } else if ev.id == demo_id {
                    let _ = proxy.send_event(UserWakeup::ToggleDemo);
                } else if ev.id == quit_id {
                    let _ = proxy.send_event(UserWakeup::Quit);
                    break;
                }
            }
        })
        .ok();

    Some(tray)
}

mod platform {
    use winit::dpi::{PhysicalPosition, PhysicalSize};
    use winit::window::Window;

    /// `NSWindowCollectionBehavior` bitmask for the macOS overlay window:
    /// - `1 << 0` (`CanJoinAllSpaces`): stay visible across all Spaces.
    /// - `1 << 3` (`Transient`): float in Spaces and hide during Mission Control / Exposé so a
    ///   full-screen `NSStatusWindowLevel` window never blanks out Spaces-bar Desktop previews
    ///   (must never use `Stationary` `1 << 4` or `Managed` `1 << 2`).
    /// - `1 << 6` (`IgnoresCycle`): exclude from Cmd+` window cycling.
    /// - `1 << 8` (`FullScreenAuxiliary`): allow displaying alongside full-screen apps.
    /// - `1 << 12` (`FullScreenDisallowsTiling`): prevent Split View tiling.
    pub(crate) const MACOS_OVERLAY_COLLECTION_BEHAVIOR: usize =
        (1 << 0) | (1 << 3) | (1 << 6) | (1 << 8) | (1 << 12);

    #[cfg(target_os = "macos")]
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSPoint {
        x: f64,
        y: f64,
    }
    #[cfg(target_os = "macos")]
    unsafe impl objc::Encode for NSPoint {
        fn encode() -> objc::Encoding {
            unsafe { objc::Encoding::from_str("{CGPoint=dd}") }
        }
    }

    #[cfg(target_os = "macos")]
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSSize {
        width: f64,
        height: f64,
    }
    #[cfg(target_os = "macos")]
    unsafe impl objc::Encode for NSSize {
        fn encode() -> objc::Encoding {
            unsafe { objc::Encoding::from_str("{CGSize=dd}") }
        }
    }

    #[cfg(target_os = "macos")]
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSRect {
        origin: NSPoint,
        size: NSSize,
    }
    #[cfg(target_os = "macos")]
    unsafe impl objc::Encode for NSRect {
        fn encode() -> objc::Encoding {
            unsafe { objc::Encoding::from_str("{CGRect={CGPoint=dd}{CGSize=dd}}") }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unexpected_cfgs)]
    pub fn macos_set_accessory_app() {
        use objc::runtime::Object;
        use objc::{class, msg_send, sel, sel_impl};
        unsafe {
            let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
            if !app.is_null() {
                // NSApplicationActivationPolicyAccessory = 1 (no Dock icon)
                let _: bool = msg_send![app, setActivationPolicy: 1isize];
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unexpected_cfgs)]
    unsafe fn macos_set_nswindow_subrect(ns_window: *mut objc::runtime::Object, subrect: [f64; 4]) {
        use objc::runtime::{Object, YES};
        use objc::{class, msg_send, sel, sel_impl};

        let mut screen: *mut Object = msg_send![ns_window, screen];
        if screen.is_null() {
            screen = msg_send![class!(NSScreen), mainScreen];
        }
        if !screen.is_null() {
            let sf: NSRect = msg_send![screen, frame];
            let frame = NSRect {
                origin: NSPoint {
                    x: sf.origin.x + subrect[0],
                    y: sf.origin.y + (sf.size.height - subrect[3]),
                },
                size: NSSize {
                    width: (subrect[2] - subrect[0]).max(32.0),
                    height: (subrect[3] - subrect[1]).max(32.0),
                },
            };
            let _: () = msg_send![ns_window, setFrame: frame display: YES];
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unexpected_cfgs)]
    pub fn configure_overlay_window(window: &Window, subrect: [f64; 4]) {
        use objc::runtime::{Object, NO, YES};
        use objc::{class, msg_send, sel, sel_impl};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        if let Ok(handle) = window.window_handle() {
            if let RawWindowHandle::AppKit(appkit) = handle.as_raw() {
                unsafe {
                    let ns_view = appkit.ns_view.as_ptr() as *mut Object;
                    let ns_window: *mut Object = msg_send![ns_view, window];
                    if !ns_window.is_null() {
                        // NSStatusWindowLevel (25) floats above normal windows, Dock, and Menu Bar
                        let _: () = msg_send![ns_window, setLevel: 25isize];
                        let _: () = msg_send![ns_window, setHasShadow: NO];
                        let _: () = msg_send![ns_window, setIgnoresMouseEvents: YES];
                        let _: () = msg_send![ns_window, setOpaque: NO];
                        let _: () = msg_send![ns_window, setHidesOnDeactivate: NO];
                        let clear_color: *mut Object = msg_send![class!(NSColor), clearColor];
                        let _: () = msg_send![ns_window, setBackgroundColor: clear_color];
                        let _: () = msg_send![
                            ns_window,
                            setCollectionBehavior: MACOS_OVERLAY_COLLECTION_BEHAVIOR
                        ];
                        macos_set_nswindow_subrect(ns_window, subrect);
                    }
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unexpected_cfgs)]
    pub fn apply_window_subrect(
        window: &Window,
        _mon_pos_px: PhysicalPosition<i32>,
        _scale: f64,
        subrect: [f64; 4],
    ) {
        use objc::runtime::Object;
        use objc::{msg_send, sel, sel_impl};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        if let Ok(handle) = window.window_handle() {
            if let RawWindowHandle::AppKit(appkit) = handle.as_raw() {
                unsafe {
                    let ns_view = appkit.ns_view.as_ptr() as *mut Object;
                    let ns_window: *mut Object = msg_send![ns_view, window];
                    if !ns_window.is_null() {
                        macos_set_nswindow_subrect(ns_window, subrect);
                    }
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unexpected_cfgs)]
    pub fn set_window_passthrough(window: &Window, passthrough: bool) {
        use objc::runtime::{Object, NO, YES};
        use objc::{class, msg_send, sel, sel_impl};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let _ = window.set_cursor_hittest(!passthrough);
        if let Ok(handle) = window.window_handle() {
            if let RawWindowHandle::AppKit(appkit) = handle.as_raw() {
                unsafe {
                    let ns_view = appkit.ns_view.as_ptr() as *mut Object;
                    let ns_window: *mut Object = msg_send![ns_view, window];
                    if !ns_window.is_null() {
                        let ignore = if passthrough { YES } else { NO };
                        let _: () = msg_send![ns_window, setIgnoresMouseEvents: ignore];
                        if !passthrough {
                            let nil: *mut Object = std::ptr::null_mut();
                            let _: () = msg_send![ns_window, makeKeyAndOrderFront: nil];
                            let app: *mut Object =
                                msg_send![class!(NSApplication), sharedApplication];
                            if !app.is_null() {
                                let _: () = msg_send![app, activateIgnoringOtherApps: YES];
                            }
                        }
                    }
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(unexpected_cfgs)]
    pub fn cursor_screen_uv(
        window: &Window,
        _mon_pos_px: PhysicalPosition<i32>,
        _mon_size_px: PhysicalSize<u32>,
    ) -> Option<[f32; 2]> {
        use objc::runtime::Object;
        use objc::{class, msg_send, sel, sel_impl};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return None;
        };
        unsafe {
            let ns_view = appkit.ns_view.as_ptr() as *mut Object;
            let ns_window: *mut Object = msg_send![ns_view, window];
            if ns_window.is_null() {
                return None;
            }
            let mut screen: *mut Object = msg_send![ns_window, screen];
            if screen.is_null() {
                screen = msg_send![class!(NSScreen), mainScreen];
            }
            if screen.is_null() {
                return None;
            }
            let mouse: NSPoint = msg_send![class!(NSEvent), mouseLocation];
            let frame: NSRect = msg_send![screen, frame];
            if frame.size.width <= 1.0 || frame.size.height <= 1.0 {
                return None;
            }
            let ux = ((mouse.x - frame.origin.x) / frame.size.width) as f32;
            let uy = ((mouse.y - frame.origin.y) / frame.size.height) as f32;
            if (0.0..=1.0).contains(&ux) && (0.0..=1.0).contains(&uy) {
                Some([ux, uy])
            } else {
                None
            }
        }
    }

    #[cfg(target_os = "windows")]
    pub fn configure_overlay_window(window: &Window, _subrect: [f64; 4]) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
        };

        if let Ok(handle) = window.window_handle() {
            if let RawWindowHandle::Win32(win32) = handle.as_raw() {
                unsafe {
                    let hwnd = win32.hwnd.get() as HWND;
                    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                    let new_ex = ex
                        | (WS_EX_TOOLWINDOW as isize)
                        | (WS_EX_NOACTIVATE as isize)
                        | (WS_EX_TRANSPARENT as isize)
                        | (WS_EX_LAYERED as isize);
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    pub fn set_window_passthrough(window: &Window, passthrough: bool) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_TRANSPARENT,
        };

        let _ = window.set_cursor_hittest(!passthrough);
        if let Ok(handle) = window.window_handle() {
            if let RawWindowHandle::Win32(win32) = handle.as_raw() {
                unsafe {
                    let hwnd = win32.hwnd.get() as HWND;
                    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                    let new_ex = if passthrough {
                        ex | (WS_EX_TRANSPARENT as isize)
                    } else {
                        ex & !(WS_EX_TRANSPARENT as isize)
                    };
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
                }
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn apply_window_subrect(
        window: &Window,
        mon_pos_px: PhysicalPosition<i32>,
        scale: f64,
        subrect: [f64; 4],
    ) {
        let s = scale.max(0.5);
        let off_x = (subrect[0] * s).round() as i32;
        let off_y = (subrect[1] * s).round() as i32;
        let win_w = (((subrect[2] - subrect[0]) * s).round() as u32).max(32);
        let win_h = (((subrect[3] - subrect[1]) * s).round() as u32).max(32);
        window.set_outer_position(PhysicalPosition::new(
            mon_pos_px.x + off_x,
            mon_pos_px.y + off_y,
        ));
        let _ = window.request_inner_size(PhysicalSize::new(win_w, win_h));
    }

    #[cfg(target_os = "windows")]
    pub fn cursor_screen_uv(
        _window: &Window,
        mon_pos_px: PhysicalPosition<i32>,
        mon_size_px: PhysicalSize<u32>,
    ) -> Option<[f32; 2]> {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

        unsafe {
            let mut pt = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut pt) == 0 {
                return None;
            }
            let w = mon_size_px.width as f32;
            let h = mon_size_px.height as f32;
            if w <= 1.0 || h <= 1.0 {
                return None;
            }
            let ux = (pt.x - mon_pos_px.x) as f32 / w;
            let uy = 1.0 - ((pt.y - mon_pos_px.y) as f32 / h);
            if (0.0..=1.0).contains(&ux) && (0.0..=1.0).contains(&uy) {
                Some([ux, uy])
            } else {
                None
            }
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub fn configure_overlay_window(_window: &Window, _subrect: [f64; 4]) {}

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub fn set_window_passthrough(window: &Window, passthrough: bool) {
        let _ = window.set_cursor_hittest(!passthrough);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub fn cursor_screen_uv(
        _window: &Window,
        _mon_pos_px: PhysicalPosition<i32>,
        _mon_size_px: PhysicalSize<u32>,
    ) -> Option<[f32; 2]> {
        None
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
