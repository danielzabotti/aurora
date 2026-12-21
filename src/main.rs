mod config;
mod font;
mod harnesses;
mod ipc;
mod overlay;
mod platform;
mod renderer;
mod service;
mod sqlite_ro;
mod state;
mod tray;
mod ui;

use crate::config::{
    clamp_glow, clamp_height, clamp_width, Placement, UserConfig, DEFAULT_GLOW_SCALE,
    DEFAULT_HEIGHT_SCALE, DEFAULT_WIDTH_SCALE,
};
use crate::ipc::{http_get_status, http_post_control, send_udp_event, ControlCommand};
use crate::overlay::UserWakeup;
use crate::state::{AuroraEvent, AuroraStore, SessionStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use winit::event_loop::EventLoopProxy;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(|s| s.as_str()) {
        None => run_overlay_cmd(&[]),
        Some("run") => run_overlay_cmd(&args[1..]),
        Some("hook") => run_hook_cmd(&args[1..]),
        Some("emit") => run_emit_cmd(&args[1..]),
        Some("hud") => run_hud_cmd(&args[1..]),
        Some("spectrum") => run_spectrum_cmd(&args[1..]),
        Some("placement") => run_placement_cmd(&args[1..]),
        Some("demo") => run_demo_cmd(&args[1..]),
        Some("config") => run_config_cmd(&args[1..]),
        Some("size") => run_size_cmd(&args[1..]),
        Some("status") => run_status_cmd(),
        Some("quit") => run_quit_cmd(),
        Some("install") => run_install_cmd(&args[1..]),
        Some("uninstall") => run_uninstall_cmd(&args[1..]),
        Some("service") => service::run_service_cmd(&args[1..]),
        Some("-V") | Some("--version") | Some("version") => {
            println!("aurora {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some("-h") | Some("--help") | Some("help") => {
            print_help();
            0
        }
        Some(flag) if flag.starts_with("--") => run_overlay_cmd(&args),
        Some(other) => {
            eprintln!("Unknown command: {other}\n");
            print_help();
            2
        }
    };
    std::process::exit(code);
}

fn run_overlay_cmd(args: &[String]) -> i32 {
    let mut cfg = UserConfig::load();
    let mut demo = false;
    let mut config_open = false;
    let mut monitor: Option<usize> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--hud" => cfg.hud_enabled = true,
            "--spectrum" => cfg.spectrum_enabled = true,
            "--placement" => {
                i += 1;
                if let Some(p) = args.get(i).and_then(|s| Placement::parse(s)) {
                    cfg.placement = p;
                } else {
                    eprintln!("--placement expects one of: bottom, top, left, right");
                    return 2;
                }
            }
            "--demo" => demo = true,
            "--config" => config_open = true,
            "--width" => {
                i += 1;
                if let Some(pct) = args.get(i).and_then(|s| s.parse::<f32>().ok()) {
                    cfg.width_scale = clamp_width(pct / 100.0);
                }
            }
            "--height" => {
                i += 1;
                if let Some(pct) = args.get(i).and_then(|s| s.parse::<f32>().ok()) {
                    cfg.height_scale = clamp_height(pct / 100.0);
                }
            }
            "--glow" => {
                i += 1;
                if let Some(pct) = args.get(i).and_then(|s| s.parse::<f32>().ok()) {
                    cfg.glow_scale = clamp_glow(pct / 100.0);
                }
            }
            "--monitor" => {
                i += 1;
                monitor = args.get(i).and_then(|s| s.parse().ok());
            }
            "--idle-dim-secs" => {
                i += 1;
                if let Some(secs) = args.get(i).and_then(|s| s.parse().ok()) {
                    cfg.idle_dim_secs = secs;
                }
            }
            other => {
                eprintln!("Unknown option: {other}");
                return 2;
            }
        }
        i += 1;
    }

    let store = Arc::new(Mutex::new(AuroraStore::from_config(
        &cfg,
        demo,
        config_open,
    )));
    let shutdown = Arc::new(AtomicBool::new(false));
    let proxy_cell: Arc<Mutex<Option<EventLoopProxy<UserWakeup>>>> = Arc::new(Mutex::new(None));
    let wakeup: Arc<dyn Fn() + Send + Sync> = {
        let cell = Arc::clone(&proxy_cell);
        Arc::new(move || {
            if let Ok(guard) = cell.lock() {
                if let Some(p) = guard.as_ref() {
                    let _ = p.send_event(UserWakeup::Redraw);
                }
            }
        })
    };

    ipc::start_ipc_servers(
        Arc::clone(&store),
        Arc::clone(&wakeup),
        Arc::clone(&shutdown),
    );
    harnesses::start_watchers(
        Arc::clone(&store),
        Arc::clone(&wakeup),
        Arc::clone(&shutdown),
    );

    if let Err(e) = overlay::run_overlay(store, monitor, Arc::clone(&shutdown), proxy_cell) {
        eprintln!("aurora error: {e}");
        shutdown.store(true, Ordering::Relaxed);
        return 1;
    }
    shutdown.store(true, Ordering::Relaxed);
    0
}

fn run_hook_cmd(args: &[String]) -> i32 {
    match args.first().map(|s| s.as_str()) {
        Some("antigravity") => harnesses::antigravity::run_hook(),
        Some("claude") => harnesses::claude::run_hook(),
        Some("gemini") => harnesses::gemini::run_hook(),
        _ => {
            eprintln!("Usage: aurora hook <antigravity|claude|gemini>");
            2
        }
    }
}

fn run_emit_cmd(args: &[String]) -> i32 {
    let Some(state_arg) = args.first().map(|s| s.as_str()) else {
        eprintln!("Usage: aurora emit <idle|active|synthesis|intervention> [--harness NAME] [--session ID] [--agents N] [--label TEXT]");
        return 2;
    };

    let mut harness = "custom".to_string();
    let mut session = "cli".to_string();
    let mut agents: u32 = 1;
    let mut label = String::new();
    let mut is_error = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--harness" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    harness = v.clone();
                }
            }
            "--session" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    session = v.clone();
                }
            }
            "--agents" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    agents = v;
                }
            }
            "--label" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    label = v.clone();
                }
            }
            "--error" => is_error = true,
            other => {
                eprintln!("Unknown option: {other}");
                return 2;
            }
        }
        i += 1;
    }

    let (status, subagent_count) = match state_arg {
        "idle" => (SessionStatus::Idle, 0),
        "active" => (SessionStatus::Running, 0),
        "synthesis" => (SessionStatus::Running, agents.saturating_sub(1).max(1)),
        "intervention" => (SessionStatus::Intervention, 0),
        other => {
            eprintln!("Unknown state '{other}'. Expected idle|active|synthesis|intervention");
            return 2;
        }
    };

    let ev = AuroraEvent {
        harness,
        session_id: session,
        status,
        subagent_count,
        label,
        is_error,
        pulse: true,
        decay_secs: None,
    };

    if let Err(e) = send_udp_event(&ev) {
        eprintln!("Failed to emit event: {e}");
        return 1;
    }
    0
}

fn run_hud_cmd(args: &[String]) -> i32 {
    let mode = args.first().map(|s| s.as_str()).unwrap_or("toggle");
    if !matches!(mode, "on" | "off" | "toggle") {
        eprintln!("Usage: aurora hud [on|off|toggle]");
        return 2;
    }
    match http_post_control(&ControlCommand {
        hud: Some(mode.to_string()),
        ..Default::default()
    }) {
        Ok(body) => {
            println!("{body}");
            0
        }
        Err(e) => {
            eprintln!("Failed to contact running Aurora instance: {e}");
            1
        }
    }
}

fn run_spectrum_cmd(args: &[String]) -> i32 {
    let mode = args.first().map(|s| s.as_str()).unwrap_or("toggle");
    if !matches!(mode, "on" | "off" | "toggle") {
        eprintln!("Usage: aurora spectrum [on|off|toggle]");
        return 2;
    }
    match http_post_control(&ControlCommand {
        spectrum: Some(mode.to_string()),
        ..Default::default()
    }) {
        Ok(body) => {
            println!("{body}");
            0
        }
        Err(_) => {
            let mut cfg = UserConfig::load();
            cfg.spectrum_enabled = match mode {
                "on" => true,
                "off" => false,
                _ => !cfg.spectrum_enabled,
            };
            if let Err(e) = cfg.save() {
                eprintln!("Failed to save config: {e}");
                return 1;
            }
            println!(
                "{{\"ok\":true,\"saved_offline\":true,\"spectrum_enabled\":{}}}",
                cfg.spectrum_enabled
            );
            0
        }
    }
}

fn run_placement_cmd(args: &[String]) -> i32 {
    let Some(arg) = args.first().map(|s| s.as_str()) else {
        let cfg = UserConfig::load();
        println!("Saved placement: {}", cfg.placement.as_str());
        return 0;
    };
    let Some(p) = Placement::parse(arg) else {
        eprintln!("Usage: aurora placement [bottom|top|left|right]");
        return 2;
    };
    match http_post_control(&ControlCommand {
        placement: Some(p.as_str().to_string()),
        ..Default::default()
    }) {
        Ok(body) => {
            println!("{body}");
            0
        }
        Err(_) => {
            let mut cfg = UserConfig::load();
            cfg.placement = p;
            if let Err(e) = cfg.save() {
                eprintln!("Failed to save config: {e}");
                return 1;
            }
            println!(
                "{{\"ok\":true,\"saved_offline\":true,\"placement\":\"{}\"}}",
                cfg.placement.as_str()
            );
            0
        }
    }
}

fn run_demo_cmd(args: &[String]) -> i32 {
    let mode = args.first().map(|s| s.as_str()).unwrap_or("toggle");
    if !matches!(mode, "on" | "off" | "toggle") {
        eprintln!("Usage: aurora demo [on|off|toggle]");
        return 2;
    }
    match http_post_control(&ControlCommand {
        demo: Some(mode.to_string()),
        ..Default::default()
    }) {
        Ok(body) => {
            println!("{body}");
            0
        }
        Err(e) => {
            eprintln!("Failed to contact running Aurora instance: {e}");
            1
        }
    }
}

fn run_config_cmd(args: &[String]) -> i32 {
    let mode = args.first().map(|s| s.as_str()).unwrap_or("toggle");
    if !matches!(mode, "on" | "off" | "toggle") {
        eprintln!("Usage: aurora config [on|off|toggle]");
        return 2;
    }
    match http_post_control(&ControlCommand {
        config: Some(mode.to_string()),
        ..Default::default()
    }) {
        Ok(body) => {
            println!("{body}");
            0
        }
        Err(e) => {
            eprintln!("Failed to contact running Aurora instance: {e}");
            1
        }
    }
}

fn run_size_cmd(args: &[String]) -> i32 {
    let mut width_pct: Option<f32> = None;
    let mut height_pct: Option<f32> = None;
    let mut glow_pct: Option<f32> = None;
    let mut reset = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--width" => {
                i += 1;
                let Some(val) = args.get(i).and_then(|s| s.parse::<f32>().ok()) else {
                    eprintln!("--width requires a percentage number (15..100)");
                    return 2;
                };
                width_pct = Some(val);
            }
            "--height" => {
                i += 1;
                let Some(val) = args.get(i).and_then(|s| s.parse::<f32>().ok()) else {
                    eprintln!("--height requires a percentage number (20..200)");
                    return 2;
                };
                height_pct = Some(val);
            }
            "--glow" => {
                i += 1;
                let Some(val) = args.get(i).and_then(|s| s.parse::<f32>().ok()) else {
                    eprintln!("--glow requires a percentage number (0..200)");
                    return 2;
                };
                glow_pct = Some(val);
            }
            "--reset" => reset = true,
            other => {
                eprintln!("Unknown option: {other}");
                return 2;
            }
        }
        i += 1;
    }

    if !reset && width_pct.is_none() && height_pct.is_none() && glow_pct.is_none() {
        let cfg = UserConfig::load();
        println!(
            "Saved size: width={}%, height={}%, glow={}%",
            (cfg.width_scale * 100.0).round() as u32,
            (cfg.height_scale * 100.0).round() as u32,
            (cfg.glow_scale * 100.0).round() as u32
        );
        return 0;
    }

    match http_post_control(&ControlCommand {
        width_pct,
        height_pct,
        glow_pct,
        reset_size: if reset { Some(true) } else { None },
        ..Default::default()
    }) {
        Ok(body) => {
            println!("{body}");
            0
        }
        Err(_) => {
            // Aurora is not running; persist directly to UserConfig
            let mut cfg = UserConfig::load();
            if reset {
                cfg.width_scale = DEFAULT_WIDTH_SCALE;
                cfg.height_scale = DEFAULT_HEIGHT_SCALE;
                cfg.glow_scale = DEFAULT_GLOW_SCALE;
            } else {
                if let Some(w) = width_pct {
                    cfg.width_scale = clamp_width(w / 100.0);
                }
                if let Some(h) = height_pct {
                    cfg.height_scale = clamp_height(h / 100.0);
                }
                if let Some(g) = glow_pct {
                    cfg.glow_scale = clamp_glow(g / 100.0);
                }
            }
            if let Err(e) = cfg.save() {
                eprintln!("Failed to save config: {e}");
                return 1;
            }
            println!(
                "{{\"ok\":true,\"saved_offline\":true,\"width_pct\":{},\"height_pct\":{},\"glow_pct\":{}}}",
                (cfg.width_scale * 100.0).round() as u32,
                (cfg.height_scale * 100.0).round() as u32,
                (cfg.glow_scale * 100.0).round() as u32
            );
            0
        }
    }
}

fn run_status_cmd() -> i32 {
    match http_get_status() {
        Ok(body) => {
            println!("{body}");
            0
        }
        Err(e) => {
            eprintln!("Aurora is not running (127.0.0.1:47832 unreachable): {e}");
            1
        }
    }
}

fn run_quit_cmd() -> i32 {
    match http_post_control(&ControlCommand {
        quit: Some(true),
        ..Default::default()
    }) {
        Ok(body) => {
            println!("{body}");
            0
        }
        Err(e) => {
            eprintln!("Failed to stop Aurora: {e}");
            1
        }
    }
}

fn run_install_cmd(args: &[String]) -> i32 {
    let target = args.first().map(|s| s.as_str());
    let print_only = args.iter().any(|a| a == "--print");
    let detected_only = args.iter().any(|a| a == "--detected");
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Cannot resolve aurora binary path: {e}");
            return 1;
        }
    };
    let res = match target {
        Some("antigravity") => harnesses::antigravity::install_hooks(&exe, print_only),
        Some("claude") => harnesses::claude::install_hooks(&exe, print_only),
        Some("gemini") => harnesses::gemini::install_hooks(&exe, print_only),
        Some("all") => install_all_hooks(&exe, print_only, detected_only),
        _ => {
            eprintln!(
                "Usage: aurora install <antigravity|claude|gemini|all> [--detected] [--print]"
            );
            return 2;
        }
    };
    if let Err(e) = res {
        eprintln!("Install failed: {e}");
        1
    } else {
        0
    }
}

fn install_all_hooks(
    exe: &std::path::Path,
    print_only: bool,
    detected_only: bool,
) -> Result<(), String> {
    let home = dirs::home_dir();
    let has_gemini = home
        .as_ref()
        .map(|h| h.join(".gemini").is_dir())
        .unwrap_or(false);
    let has_claude = home
        .as_ref()
        .map(|h| h.join(".claude").is_dir())
        .unwrap_or(false);
    let has_agy = home
        .as_ref()
        .map(|h| {
            h.join(".gemini").join("antigravity").is_dir()
                || h.join(".gemini").join("antigravity-ide").is_dir()
                || h.join(".gemini").join("antigravity-cli").is_dir()
                || h.join(".gemini").join("config").is_dir()
        })
        .unwrap_or(false);

    if !detected_only || has_agy {
        harnesses::antigravity::install_hooks(exe, print_only)?;
    }
    if !detected_only || has_claude {
        harnesses::claude::install_hooks(exe, print_only)?;
    }
    if !detected_only || has_gemini {
        harnesses::gemini::install_hooks(exe, print_only)?;
    }
    if detected_only && !has_agy && !has_claude && !has_gemini {
        println!("No Antigravity, Claude Code, or Gemini CLI directories detected; skipped hook installation.");
    }
    Ok(())
}

fn run_uninstall_cmd(args: &[String]) -> i32 {
    let res = match args.first().map(|s| s.as_str()) {
        Some("antigravity") => harnesses::antigravity::uninstall_hooks(),
        Some("claude") => harnesses::claude::uninstall_hooks(),
        Some("gemini") => harnesses::gemini::uninstall_hooks(),
        Some("all") => harnesses::antigravity::uninstall_hooks()
            .and_then(|()| harnesses::claude::uninstall_hooks())
            .and_then(|()| harnesses::gemini::uninstall_hooks()),
        _ => {
            eprintln!("Usage: aurora uninstall <antigravity|claude|gemini|all>");
            return 2;
        }
    };
    if let Err(e) = res {
        eprintln!("Uninstall failed: {e}");
        1
    } else {
        0
    }
}

fn print_help() {
    println!(
        "Aurora — Northern-lights status overlay for AI agent harnesses\n\n\
         USAGE:\n  \
           aurora [run] [--hud] [--spectrum] [--placement bottom|top|left|right] [--demo] [--config] [--width PCT] [--height PCT] [--glow PCT] [--monitor INDEX] [--idle-dim-secs N]\n  \
           aurora config [on|off|toggle]\n  \
           aurora spectrum [on|off|toggle]\n  \
           aurora placement [bottom|top|left|right]\n  \
           aurora size [--width 15..100] [--height 20..200] [--glow 0..200] [--reset]\n  \
           aurora hook <antigravity|claude|gemini>\n  \
           aurora emit <idle|active|synthesis|intervention> [--harness NAME] [--session ID] [--agents N] [--label TEXT]\n  \
           aurora hud [on|off|toggle]\n  \
           aurora demo [on|off|toggle]\n  \
           aurora status\n  \
           aurora quit\n  \
           aurora install <antigravity|claude|gemini|all> [--detected] [--print]\n  \
           aurora uninstall <antigravity|claude|gemini|all>\n  \
           aurora service <install [overlay-flags...]|uninstall|status>\n  \
           aurora --version"
    );
}
