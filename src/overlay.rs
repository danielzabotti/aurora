use crate::config::Placement;
use crate::renderer::{AuroraRenderer, InterpolatedVisual};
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

        let placement = self
            .store
            .lock()
            .map(|g| g.placement)
            .unwrap_or(Placement::Bottom);
        self.current_placement = placement;

        let monitor = self
            .monitor_idx
            .and_then(|idx| event_loop.available_monitors().nth(idx))
            .or_else(|| event_loop.primary_monitor())
            .or_else(|| event_loop.available_monitors().next());

        let (pos, size, scale) = compute_window_geometry(monitor.as_ref());
        self.scale_factor = scale;

        let attrs = WindowAttributes::default()
            .with_title("Aurora")
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_inner_size(size)
            .with_position(pos);

        let win = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("aurora: failed to create overlay window: {e}");
                event_loop.exit();
                return;
            }
        };

        // Associate window with monitor first, then set NSStatusWindowLevel and full-screen frame
        win.set_outer_position(pos);
        platform::configure_overlay_window(&win);

        match AuroraRenderer::new(Arc::clone(&win)) {
            Ok(r) => {
                let (target, hud, spectrum, w_scale, h_scale, cfg_open) = {
                    let g = self.store.lock().unwrap();
                    (
                        g.resolve_visual(Instant::now()),
                        g.hud_enabled,
                        g.spectrum_enabled,
                        g.width_scale,
                        g.height_scale,
                        g.config_open,
                    )
                };
                self.passthrough_active = !cfg_open;
                platform::set_window_passthrough(&win, self.passthrough_active);
                self.vis = Some(InterpolatedVisual::from_target(
                    &target, hud, spectrum, w_scale, h_scale, cfg_open,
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
                let pos = [position.x as f32, position.y as f32];
                let mut g = self.store.lock().unwrap();
                if g.config_open {
                    if let Some(w) = &self.window {
                        let sz = w.inner_size();
                        let layout = ConfigCardLayout::compute(
                            sz.width as f32,
                            sz.height as f32,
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
                                let sz = w.inner_size();
                                let layout = ConfigCardLayout::compute(
                                    sz.width as f32,
                                    sz.height as f32,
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
                    let cfg_open = g.config_open;
                    let snap = g.snapshot(now);
                    let quit = g.quit_requested;
                    (
                        target, pulse, hud, spectrum, pl, ws, hs, cfg_open, snap, quit,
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

                    self.is_hovered = if config_open {
                        false
                    } else if let Some(uv) = platform::cursor_window_uv(w) {
                        let sz = w.inner_size();
                        ui::is_cursor_in_hide_zone(
                            uv,
                            placement,
                            vis.width_scale,
                            vis.height_scale,
                            vis.wave_height,
                            vis.hud_opacity,
                            vis.spectrum_opacity,
                            self.is_hovered,
                            sz.width as f32,
                            sz.height as f32,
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
                        config_open,
                        self.is_hovered,
                    );
                    match r.render(
                        vis,
                        &snap,
                        &self.ui_state,
                        width_scale,
                        height_scale,
                        self.scale_factor,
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
    let config_item = MenuItem::new("Configure Size...", true, None);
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
    use winit::window::Window;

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
    pub fn configure_overlay_window(window: &Window) {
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
                        let clear_color: *mut Object = msg_send![class!(NSColor), clearColor];
                        let _: () = msg_send![ns_window, setBackgroundColor: clear_color];
                        // CanJoinAllSpaces (1<<0) | Stationary (1<<4) | IgnoresCycle (1<<6) | FullScreenAuxiliary (1<<8)
                        let behavior: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
                        let _: () = msg_send![ns_window, setCollectionBehavior: behavior];
                        // Ensure AppKit does not clamp frame around Menu Bar or Dock
                        let screen: *mut Object = msg_send![ns_window, screen];
                        if !screen.is_null() {
                            let screen_frame: NSRect = msg_send![screen, frame];
                            let _: () = msg_send![ns_window, setFrame: screen_frame display: YES];
                        }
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
    pub fn cursor_window_uv(window: &Window) -> Option<[f32; 2]> {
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
            let mouse: NSPoint = msg_send![class!(NSEvent), mouseLocation];
            let frame: NSRect = msg_send![ns_window, frame];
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
    pub fn configure_overlay_window(window: &Window) {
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

    #[cfg(target_os = "windows")]
    pub fn cursor_window_uv(window: &Window) -> Option<[f32; 2]> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};

        let handle = window.window_handle().ok()?;
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return None;
        };
        unsafe {
            let hwnd = win32.hwnd.get() as HWND;
            let mut pt = POINT { x: 0, y: 0 };
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetCursorPos(&mut pt) == 0 || GetWindowRect(hwnd, &mut rect) == 0 {
                return None;
            }
            let w = (rect.right - rect.left) as f32;
            let h = (rect.bottom - rect.top) as f32;
            if w <= 1.0 || h <= 1.0 {
                return None;
            }
            let ux = (pt.x - rect.left) as f32 / w;
            let uy = 1.0 - ((pt.y - rect.top) as f32 / h);
            if (0.0..=1.0).contains(&ux) && (0.0..=1.0).contains(&uy) {
                Some([ux, uy])
            } else {
                None
            }
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub fn configure_overlay_window(_window: &Window) {}

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub fn set_window_passthrough(window: &Window, passthrough: bool) {
        let _ = window.set_cursor_hittest(!passthrough);
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub fn cursor_window_uv(_window: &Window) -> Option<[f32; 2]> {
        None
    }
}
