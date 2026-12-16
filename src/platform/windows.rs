use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetCursorPos, GetWindow, GetWindowLongPtrW, IsWindowVisible,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, GW_HWNDPREV,
    HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::platform::windows::WindowAttributesExtWindows;
use winit::window::{Window, WindowAttributes};

pub fn init_app_policy() {}

pub fn configure_window_attributes(attrs: WindowAttributes) -> WindowAttributes {
    attrs
        .with_skip_taskbar(true)
        .with_no_redirection_bitmap(true)
        .with_undecorated_shadow(false)
        .with_active(false)
}

pub fn wgpu_instance_descriptor() -> wgpu::InstanceDescriptor {
    wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        backend_options: wgpu::BackendOptions {
            dx12: wgpu::Dx12BackendOptions {
                presentation_system: wgpu::wgt::Dx12SwapchainKind::DxgiFromVisual,
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    }
}

fn window_hwnd(window: &Window) -> Option<HWND> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get() as HWND),
        _ => None,
    }
}

pub(crate) fn compute_overlay_exstyle(current_ex: isize, passthrough: bool) -> isize {
    let mut new_ex = (current_ex & !(WS_EX_APPWINDOW as isize))
        | (WS_EX_TOOLWINDOW as isize)
        | (WS_EX_NOREDIRECTIONBITMAP as isize)
        | (WS_EX_TOPMOST as isize);
    if passthrough {
        new_ex |=
            (WS_EX_NOACTIVATE as isize) | (WS_EX_TRANSPARENT as isize) | (WS_EX_LAYERED as isize);
    } else {
        new_ex &= !((WS_EX_NOACTIVATE as isize)
            | (WS_EX_TRANSPARENT as isize)
            | (WS_EX_LAYERED as isize));
    }
    new_ex
}

unsafe fn apply_exstyle(hwnd: HWND, passthrough: bool, rehide_for_shell: bool) {
    if rehide_for_shell {
        // Hide briefly before switching WS_EX_APPWINDOW -> WS_EX_TOOLWINDOW so Explorer
        // never keeps a stale taskbar button or Alt+Tab entry.
        ShowWindow(hwnd, SW_HIDE);
    }
    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    let new_ex = compute_overlay_exstyle(ex, passthrough);
    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);
    if rehide_for_shell {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    let swp_flags =
        SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED | if passthrough { SWP_NOACTIVATE } else { 0 };
    SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, swp_flags);
    if !passthrough {
        SetForegroundWindow(hwnd);
    }
}

pub fn configure_overlay_window(window: &Window, _subrect: [f64; 4]) {
    if let Some(hwnd) = window_hwnd(window) {
        unsafe {
            apply_exstyle(hwnd, true, true);
        }
    }
}

pub fn apply_window_subrect(
    window: &Window,
    mon_pos_px: PhysicalPosition<i32>,
    scale: f64,
    subrect: [f64; 4],
) {
    let s = scale.max(0.5);
    let off_x = (subrect[0] * s).round() as i32;
    let off_y = (subrect[1] * s).round() as i32;
    let win_w = (((subrect[2] - subrect[0]) * s).round() as i32).max(32);
    let win_h = (((subrect[3] - subrect[1]) * s).round() as i32).max(32);

    if let Some(hwnd) = window_hwnd(window) {
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                mon_pos_px.x + off_x,
                mon_pos_px.y + off_y,
                win_w,
                win_h,
                SWP_NOACTIVATE,
            );
        }
    } else {
        window.set_outer_position(PhysicalPosition::new(
            mon_pos_px.x + off_x,
            mon_pos_px.y + off_y,
        ));
        let _ = window.request_inner_size(PhysicalSize::new(win_w as u32, win_h as u32));
    }
}

pub fn set_window_passthrough(window: &Window, passthrough: bool) {
    // Do NOT call `window.set_cursor_hittest` on Windows: winit's `WindowFlags::apply_diff`
    // rewrites `GWL_EXSTYLE` from its internal flags, which strips `WS_EX_TOOLWINDOW` and
    // `WS_EX_NOACTIVATE` and re-adds `WS_EX_APPWINDOW` (bringing the taskbar icon back).
    if let Some(hwnd) = window_hwnd(window) {
        unsafe {
            apply_exstyle(hwnd, passthrough, false);
        }
    }
}

fn hwnd_class_name(hwnd: HWND) -> Option<String> {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return None;
    }
    String::from_utf16(&buf[..len as usize]).ok()
}

pub fn maintain_topmost(window: &Window) {
    let Some(hwnd) = window_hwnd(window) else {
        return;
    };
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let mut needs_raise = (ex & (WS_EX_TOPMOST as isize)) == 0;

        // Walk windows above ours in the z-order.
        // - If a Win32 popup menu ("#32768", e.g., our tray menu) is open above us, do not
        //   steal z-order from it.
        // - If the Windows taskbar ("Shell_TrayWnd" / "Shell_SecondaryTrayWnd") moved above us
        //   (which happens whenever the user clicks the taskbar), re-assert HWND_TOPMOST.
        let mut cur = GetWindow(hwnd, GW_HWNDPREV);
        let mut steps = 0;
        while !cur.is_null() && steps < 64 {
            steps += 1;
            if IsWindowVisible(cur) != 0 {
                if let Some(cls) = hwnd_class_name(cur) {
                    if cls == "#32768" {
                        return;
                    }
                    if cls == "Shell_TrayWnd" || cls == "Shell_SecondaryTrayWnd" {
                        needs_raise = true;
                    }
                }
            }
            cur = GetWindow(cur, GW_HWNDPREV);
        }

        if needs_raise {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

pub fn cursor_screen_uv(
    _window: &Window,
    mon_pos_px: PhysicalPosition<i32>,
    mon_size_px: PhysicalSize<u32>,
) -> Option<[f32; 2]> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_exstyle_clears_appwindow_and_sets_directcomp_flags() {
        let initial = WS_EX_APPWINDOW as isize;
        let pass = compute_overlay_exstyle(initial, true);
        assert_eq!(pass & (WS_EX_APPWINDOW as isize), 0);
        assert_ne!(pass & (WS_EX_TOOLWINDOW as isize), 0);
        assert_ne!(pass & (WS_EX_NOREDIRECTIONBITMAP as isize), 0);
        assert_ne!(pass & (WS_EX_TOPMOST as isize), 0);
        assert_ne!(pass & (WS_EX_TRANSPARENT as isize), 0);
        assert_ne!(pass & (WS_EX_LAYERED as isize), 0);
        assert_ne!(pass & (WS_EX_NOACTIVATE as isize), 0);

        let interactive = compute_overlay_exstyle(pass, false);
        assert_eq!(interactive & (WS_EX_APPWINDOW as isize), 0);
        assert_ne!(interactive & (WS_EX_TOOLWINDOW as isize), 0);
        assert_ne!(interactive & (WS_EX_NOREDIRECTIONBITMAP as isize), 0);
        assert_ne!(interactive & (WS_EX_TOPMOST as isize), 0);
        assert_eq!(interactive & (WS_EX_TRANSPARENT as isize), 0);
        assert_eq!(interactive & (WS_EX_LAYERED as isize), 0);
        assert_eq!(interactive & (WS_EX_NOACTIVATE as isize), 0);
    }
}
