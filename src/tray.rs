#[cfg(any(target_os = "macos", target_os = "windows"))]
use crate::config::Placement;
use crate::overlay::UserWakeup;
use winit::event_loop::EventLoopProxy;

pub struct TrayHandle {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    _icon: tray_icon::TrayIcon,
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn setup_tray(proxy: EventLoopProxy<UserWakeup>) -> Option<TrayHandle> {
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

    // 32x32 procedural northern-lights arc icon (crisp on Windows HiDPI & macOS Retina)
    const SIZE: u32 = 32;
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    let max_coord = (SIZE - 1) as f32;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let idx = ((y * SIZE + x) * 4) as usize;
            let fx = (x as f32) / max_coord;
            let fy = 1.0 - (y as f32) / max_coord;
            let curve = 0.25 + 0.45 * (-(fx - 0.5).powi(2) * 8.0).exp();
            let dist = (fy - curve).abs();
            let a = (1.0 - (dist / 0.28)).clamp(0.0, 1.0);
            if a > 0.05 {
                rgba[idx] = (fx * 120.0) as u8;
                rgba[idx + 1] = 235;
                rgba[idx + 2] = (160.0 + fx * 90.0) as u8;
                rgba[idx + 3] = (a * 255.0) as u8;
            }
        }
    }

    let icon = Icon::from_rgba(rgba, SIZE, SIZE).ok()?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Aurora Agent Status")
        .with_icon(icon)
        .with_menu_on_left_click(true)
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

    Some(TrayHandle { _icon: tray })
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn setup_tray(_proxy: EventLoopProxy<UserWakeup>) -> Option<TrayHandle> {
    None
}
