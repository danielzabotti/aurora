use crate::renderer::{AuroraRenderer, InterpolatedVisual, LOGICAL_OVERLAY_HEIGHT};
use crate::state::AuroraStore;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowAttributes, WindowId, WindowLevel};

#[derive(Debug, Clone, Copy)]
pub enum UserWakeup {
    Redraw,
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

    let mut app = OverlayApp {
        store,
        monitor_idx,
        shutdown,
        window: None,
        renderer: None,
        vis: None,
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
    last_frame: Instant,
    next_frame_at: Instant,
    scale_factor: f64,
}

impl ApplicationHandler<UserWakeup> for OverlayApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        #[cfg(target_os = "macos")]
        platform::macos_set_accessory_app();

        let monitor = self
            .monitor_idx
            .and_then(|idx| event_loop.available_monitors().nth(idx))
            .or_else(|| event_loop.primary_monitor())
            .or_else(|| event_loop.available_monitors().next());

        let (pos, size, scale) = if let Some(mon) = monitor {
            let s = mon.scale_factor();
            let mp = mon.position();
            let ms = mon.size();
            let h_px = (LOGICAL_OVERLAY_HEIGHT * s).round().max(64.0) as u32;
            let x = mp.x;
            let y = mp.y + (ms.height as i32) - (h_px as i32);
            (
                PhysicalPosition::new(x, y),
                PhysicalSize::new(ms.width.max(320), h_px),
                s,
            )
        } else {
            (
                PhysicalPosition::new(0, 800),
                PhysicalSize::new(1440, LOGICAL_OVERLAY_HEIGHT as u32),
                1.0,
            )
        };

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

        // Ensure exact physical positioning & click-through
        win.set_outer_position(pos);
        let _ = win.set_cursor_hittest(false);
        platform::configure_overlay_window(&win);

        match AuroraRenderer::new(Arc::clone(&win)) {
            Ok(r) => {
                let (target, hud) = {
                    let g = self.store.lock().unwrap();
                    (g.resolve_visual(Instant::now()), g.hud_enabled)
                };
                self.vis = Some(InterpolatedVisual::from_target(&target, hud));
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
            UserWakeup::ToggleHud => {
                if let Ok(mut g) = self.store.lock() {
                    g.hud_enabled = !g.hud_enabled;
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
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let dt = now
                    .saturating_duration_since(self.last_frame)
                    .as_secs_f32()
                    .clamp(0.001, 0.1);
                self.last_frame = now;

                let (target, pulse_energy, hud_enabled, snap, quit) = {
                    let mut g = self.store.lock().unwrap();
                    g.step_decay(dt, now);
                    let target = g.resolve_visual(now);
                    let pulse = g.pulse_energy;
                    let hud = g.hud_enabled;
                    let snap = g.snapshot(now);
                    let quit = g.quit_requested;
                    (target, pulse, hud, snap, quit)
                };

                if quit {
                    self.shutdown.store(true, Ordering::Relaxed);
                    event_loop.exit();
                    return;
                }

                if let (Some(r), Some(vis), Some(w)) =
                    (&mut self.renderer, &mut self.vis, &self.window)
                {
                    vis.step(dt, &target, hud_enabled);
                    match r.render(vis, pulse_energy, &snap, self.scale_factor) {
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
                    let interval = if vis.is_settled_dimmed_idle(&target) {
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
    use muda::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, TrayIconBuilder};

    let menu = Menu::new();
    let toggle_hud = MenuItem::new("Toggle HUD Bar", true, None);
    let toggle_demo = MenuItem::new("Toggle Demo Mode", true, None);
    let quit_item = MenuItem::new("Quit Aurora", true, None);
    let hud_id = toggle_hud.id().clone();
    let demo_id = toggle_demo.id().clone();
    let quit_id = quit_item.id().clone();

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
                if ev.id == hud_id {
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
                        // NSStatusWindowLevel (25) floats above normal windows & Dock edge
                        let _: () = msg_send![ns_window, setLevel: 25isize];
                        let _: () = msg_send![ns_window, setHasShadow: NO];
                        let _: () = msg_send![ns_window, setIgnoresMouseEvents: YES];
                        let _: () = msg_send![ns_window, setOpaque: NO];
                        let clear_color: *mut Object = msg_send![class!(NSColor), clearColor];
                        let _: () = msg_send![ns_window, setBackgroundColor: clear_color];
                        // CanJoinAllSpaces (1<<0) | Stationary (1<<4) | IgnoresCycle (1<<6) | FullScreenAuxiliary (1<<8)
                        let behavior: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
                        let _: () = msg_send![ns_window, setCollectionBehavior: behavior];
                    }
                }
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

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub fn configure_overlay_window(_window: &Window) {}
}
