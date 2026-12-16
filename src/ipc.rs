use crate::config::Placement;
use crate::state::{AuroraEvent, AuroraStore};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const UDP_PORT: u16 = 47831;
pub const HTTP_PORT: u16 = 47832;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ControlCommand {
    #[serde(default)]
    pub hud: Option<String>,
    #[serde(default)]
    pub spectrum: Option<String>,
    #[serde(default)]
    pub placement: Option<String>,
    #[serde(default)]
    pub demo: Option<String>,
    #[serde(default)]
    pub config: Option<String>,
    #[serde(default)]
    pub width_pct: Option<f32>,
    #[serde(default)]
    pub height_pct: Option<f32>,
    #[serde(default)]
    pub glow_pct: Option<f32>,
    #[serde(default)]
    pub reset_size: Option<bool>,
    #[serde(default)]
    pub quit: Option<bool>,
}

/// Send an event over localhost UDP in <0.5ms (fire-and-forget for hooks).
pub fn send_udp_event(ev: &AuroraEvent) -> std::io::Result<()> {
    let sock = UdpSocket::bind("127.0.0.1:0")?;
    let payload = serde_json::to_vec(ev)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    sock.send_to(&payload, ("127.0.0.1", UDP_PORT))?;
    Ok(())
}

pub fn http_get_status() -> std::io::Result<String> {
    let mut stream = TcpStream::connect_timeout(
        &format!("127.0.0.1:{HTTP_PORT}").parse().unwrap(),
        Duration::from_millis(800),
    )?;
    stream.set_read_timeout(Some(Duration::from_millis(1200)))?;
    let req = format!(
        "GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1:{HTTP_PORT}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw)?;
    Ok(extract_http_body(&raw).to_string())
}

pub fn http_post_control(cmd: &ControlCommand) -> std::io::Result<String> {
    let body = serde_json::to_string(cmd)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut stream = TcpStream::connect_timeout(
        &format!("127.0.0.1:{HTTP_PORT}").parse().unwrap(),
        Duration::from_millis(800),
    )?;
    stream.set_read_timeout(Some(Duration::from_millis(1200)))?;
    let req = format!(
        "POST /v1/control HTTP/1.1\r\nHost: 127.0.0.1:{HTTP_PORT}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(req.as_bytes())?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw)?;
    Ok(extract_http_body(&raw).to_string())
}

fn extract_http_body(raw: &str) -> &str {
    raw.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(raw)
}

pub fn start_ipc_servers(
    store: Arc<Mutex<AuroraStore>>,
    wakeup: Arc<dyn Fn() + Send + Sync>,
    shutdown: Arc<AtomicBool>,
) {
    // 1. UDP Event Receiver
    {
        let store = Arc::clone(&store);
        let wakeup = Arc::clone(&wakeup);
        let shutdown = Arc::clone(&shutdown);
        std::thread::Builder::new()
            .name("aurora-udp".into())
            .spawn(move || {
                let sock = match UdpSocket::bind(("127.0.0.1", UDP_PORT)) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("aurora: UDP bind 127.0.0.1:{UDP_PORT} failed: {e}");
                        return;
                    }
                };
                let _ = sock.set_read_timeout(Some(Duration::from_millis(250)));
                let mut buf = [0u8; 8192];
                while !shutdown.load(Ordering::Relaxed) {
                    match sock.recv_from(&mut buf) {
                        Ok((n, _)) => {
                            if let Ok(ev) = serde_json::from_slice::<AuroraEvent>(&buf[..n]) {
                                if let Ok(mut guard) = store.lock() {
                                    guard.apply_event(ev);
                                }
                                wakeup();
                            }
                        }
                        Err(ref e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                || e.kind() == std::io::ErrorKind::TimedOut => {}
                        Err(_) => break,
                    }
                }
            })
            .ok();
    }

    // 2. HTTP JSON Server (/v1/events, /v1/status, /v1/control)
    {
        let store = Arc::clone(&store);
        let wakeup = Arc::clone(&wakeup);
        let shutdown = Arc::clone(&shutdown);
        std::thread::Builder::new()
            .name("aurora-http".into())
            .spawn(move || {
                let listener = match TcpListener::bind(("127.0.0.1", HTTP_PORT)) {
                    Ok(l) => l,
                    Err(e) => {
                        eprintln!("aurora: HTTP bind 127.0.0.1:{HTTP_PORT} failed: {e}");
                        return;
                    }
                };
                let _ = listener.set_nonblocking(true);
                while !shutdown.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            handle_http_conn(stream, &store, &wakeup);
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(40));
                        }
                        Err(_) => break,
                    }
                }
            })
            .ok();
    }
}

fn handle_http_conn(
    mut stream: TcpStream,
    store: &Arc<Mutex<AuroraStore>>,
    wakeup: &Arc<dyn Fn() + Send + Sync>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut buf = [0u8; 16384];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req_str = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req_str.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let body = extract_http_body(&req_str).trim();

    match (method, path) {
        ("GET", "/v1/status") => {
            let snap = store.lock().unwrap().snapshot(Instant::now());
            let json = serde_json::to_string_pretty(&snap).unwrap_or_else(|_| "{}".to_string());
            write_http_json(&mut stream, 200, "OK", &json);
        }
        ("POST", "/v1/events") => match serde_json::from_str::<AuroraEvent>(body) {
            Ok(ev) => {
                store.lock().unwrap().apply_event(ev);
                wakeup();
                write_http_json(&mut stream, 200, "OK", r#"{"ok":true}"#);
            }
            Err(e) => {
                let err = serde_json::json!({ "ok": false, "error": e.to_string() }).to_string();
                write_http_json(&mut stream, 400, "Bad Request", &err);
            }
        },
        ("POST", "/v1/control") => match serde_json::from_str::<ControlCommand>(body) {
            Ok(cmd) => {
                let (
                    hud,
                    spectrum,
                    placement,
                    demo,
                    config_open,
                    width_pct,
                    height_pct,
                    glow_pct,
                    quit,
                ) = {
                    let mut guard = store.lock().unwrap();
                    let mut should_save = false;
                    if let Some(h) = cmd.hud.as_deref() {
                        match h {
                            "on" => {
                                guard.hud_enabled = true;
                                should_save = true;
                            }
                            "off" => {
                                guard.hud_enabled = false;
                                should_save = true;
                            }
                            "toggle" => {
                                guard.hud_enabled = !guard.hud_enabled;
                                should_save = true;
                            }
                            _ => {}
                        }
                    }
                    if let Some(s) = cmd.spectrum.as_deref() {
                        match s {
                            "on" => {
                                guard.spectrum_enabled = true;
                                should_save = true;
                            }
                            "off" => {
                                guard.spectrum_enabled = false;
                                should_save = true;
                            }
                            "toggle" => {
                                guard.spectrum_enabled = !guard.spectrum_enabled;
                                should_save = true;
                            }
                            _ => {}
                        }
                    }
                    if let Some(p_str) = cmd.placement.as_deref() {
                        if let Some(p) = Placement::parse(p_str) {
                            guard.placement = p;
                            guard.last_activity_at = Instant::now();
                            should_save = true;
                        }
                    }
                    if let Some(d) = cmd.demo.as_deref() {
                        match d {
                            "on" => {
                                guard.demo_mode = true;
                                guard.demo_started_at = Instant::now();
                            }
                            "off" => guard.demo_mode = false,
                            "toggle" => {
                                guard.demo_mode = !guard.demo_mode;
                                guard.demo_started_at = Instant::now();
                            }
                            _ => {}
                        }
                    }
                    if let Some(c) = cmd.config.as_deref() {
                        match c {
                            "on" => {
                                guard.config_open = true;
                                guard.last_activity_at = Instant::now();
                            }
                            "off" => guard.config_open = false,
                            "toggle" => {
                                guard.config_open = !guard.config_open;
                                guard.last_activity_at = Instant::now();
                            }
                            _ => {}
                        }
                    }
                    if cmd.reset_size == Some(true) {
                        guard.reset_dimensions();
                        should_save = true;
                    } else {
                        if cmd.width_pct.is_some() || cmd.height_pct.is_some() {
                            guard.set_dimensions(
                                cmd.width_pct.map(|p| p / 100.0),
                                cmd.height_pct.map(|p| p / 100.0),
                            );
                            should_save = true;
                        }
                        if let Some(g) = cmd.glow_pct {
                            guard.set_glow(g / 100.0);
                            should_save = true;
                        }
                    }
                    if should_save {
                        guard.save_config();
                    }
                    if cmd.quit == Some(true) {
                        guard.quit_requested = true;
                    }
                    (
                        guard.hud_enabled,
                        guard.spectrum_enabled,
                        guard.placement.as_str().to_string(),
                        guard.demo_mode,
                        guard.config_open,
                        (guard.width_scale * 100.0).round() as u32,
                        (guard.height_scale * 100.0).round() as u32,
                        (guard.glow_scale * 100.0).round() as u32,
                        guard.quit_requested,
                    )
                };
                wakeup();
                let resp = serde_json::json!({
                    "ok": true,
                    "hud_enabled": hud,
                    "spectrum_enabled": spectrum,
                    "placement": placement,
                    "demo_mode": demo,
                    "config_open": config_open,
                    "width_pct": width_pct,
                    "height_pct": height_pct,
                    "glow_pct": glow_pct,
                    "quit_requested": quit
                })
                .to_string();
                write_http_json(&mut stream, 200, "OK", &resp);
            }
            Err(e) => {
                let err = serde_json::json!({ "ok": false, "error": e.to_string() }).to_string();
                write_http_json(&mut stream, 400, "Bad Request", &err);
            }
        },
        _ => {
            write_http_json(&mut stream, 404, "Not Found", r#"{"error":"not_found"}"#);
        }
    }
}

fn write_http_json(stream: &mut TcpStream, code: u16, reason: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}
