mod font;
mod harnesses;
mod ipc;
mod overlay;
mod renderer;
mod state;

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
        Some("demo") => run_demo_cmd(&args[1..]),
        Some("status") => run_status_cmd(),
        Some("quit") => run_quit_cmd(),
        Some("install") => run_install_cmd(&args[1..]),
        Some("uninstall") => run_uninstall_cmd(&args[1..]),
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
    let mut hud = false;
    let mut demo = false;
    let mut monitor: Option<usize> = None;
    let mut idle_dim_secs: u64 = 20;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--hud" => hud = true,
            "--demo" => demo = true,
            "--monitor" => {
                i += 1;
                monitor = args.get(i).and_then(|s| s.parse().ok());
            }
            "--idle-dim-secs" => {
                i += 1;
                if let Some(secs) = args.get(i).and_then(|s| s.parse().ok()) {
                    idle_dim_secs = secs;
                }
            }
            other => {
                eprintln!("Unknown option: {other}");
                return 2;
            }
        }
        i += 1;
    }

    let store = Arc::new(Mutex::new(AuroraStore::new(hud, demo, idle_dim_secs)));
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

    ipc::start_ipc_servers(Arc::clone(&store), Arc::clone(&wakeup), Arc::clone(&shutdown));
    harnesses::start_watchers(Arc::clone(&store), Arc::clone(&wakeup), Arc::clone(&shutdown));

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
        _ => {
            eprintln!("Usage: aurora install <antigravity|claude|gemini> [--print]");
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

fn run_uninstall_cmd(args: &[String]) -> i32 {
    match args.first().map(|s| s.as_str()) {
        Some("antigravity") => match harnesses::antigravity::uninstall_hooks() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("Uninstall failed: {e}");
                1
            }
        },
        _ => {
            eprintln!("Usage: aurora uninstall <antigravity>");
            2
        }
    }
}

fn print_help() {
    println!(
        "Aurora — Northern-lights status overlay for AI agent harnesses\n\n\
         USAGE:\n  \
           aurora [run] [--hud] [--demo] [--monitor INDEX] [--idle-dim-secs N]\n  \
           aurora hook <antigravity|claude|gemini>\n  \
           aurora emit <idle|active|synthesis|intervention> [--harness NAME] [--session ID] [--agents N] [--label TEXT]\n  \
           aurora hud [on|off|toggle]\n  \
           aurora demo [on|off|toggle]\n  \
           aurora status\n  \
           aurora quit\n  \
           aurora install <antigravity|claude|gemini> [--print]\n  \
           aurora uninstall antigravity"
    );
}
