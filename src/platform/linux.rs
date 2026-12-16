use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::window::{Window, WindowAttributes};

pub fn init_app_policy() {}

pub fn configure_window_attributes(attrs: WindowAttributes) -> WindowAttributes {
    attrs
}

pub fn wgpu_instance_descriptor() -> wgpu::InstanceDescriptor {
    wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..Default::default()
    }
}

pub fn configure_overlay_window(_window: &Window, _subrect: [f64; 4]) {}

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

pub fn set_window_passthrough(window: &Window, passthrough: bool) {
    let _ = window.set_cursor_hittest(!passthrough);
}

pub fn maintain_topmost(_window: &Window) {}

pub fn cursor_screen_uv(
    _window: &Window,
    _mon_pos_px: PhysicalPosition<i32>,
    _mon_size_px: PhysicalSize<u32>,
) -> Option<[f32; 2]> {
    None
}
