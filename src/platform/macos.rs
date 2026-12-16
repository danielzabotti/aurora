use super::MACOS_OVERLAY_COLLECTION_BEHAVIOR;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::window::{Window, WindowAttributes};

#[repr(C)]
#[derive(Clone, Copy)]
struct NSPoint {
    x: f64,
    y: f64,
}
unsafe impl objc::Encode for NSPoint {
    fn encode() -> objc::Encoding {
        unsafe { objc::Encoding::from_str("{CGPoint=dd}") }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSSize {
    width: f64,
    height: f64,
}
unsafe impl objc::Encode for NSSize {
    fn encode() -> objc::Encoding {
        unsafe { objc::Encoding::from_str("{CGSize=dd}") }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRect {
    origin: NSPoint,
    size: NSSize,
}
unsafe impl objc::Encode for NSRect {
    fn encode() -> objc::Encoding {
        unsafe { objc::Encoding::from_str("{CGRect={CGPoint=dd}{CGSize=dd}}") }
    }
}

#[allow(unexpected_cfgs)]
pub fn init_app_policy() {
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

pub fn configure_window_attributes(attrs: WindowAttributes) -> WindowAttributes {
    attrs
}

pub fn wgpu_instance_descriptor() -> wgpu::InstanceDescriptor {
    wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..Default::default()
    }
}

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
                        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
                        if !app.is_null() {
                            let _: () = msg_send![app, activateIgnoringOtherApps: YES];
                        }
                    }
                }
            }
        }
    }
}

pub fn maintain_topmost(_window: &Window) {}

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
