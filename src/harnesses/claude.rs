use crate::ipc::send_udp_event;
use crate::state::{AuroraEvent, AuroraStore, SessionStatus};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub fn start_watcher(
    store: Arc<Mutex<AuroraStore>>,
    wakeup: Arc<dyn Fn() + Send + Sync>,
    shutdown: Arc<AtomicBool>,
) {
    std::thread::Builder::new()
        .name("aurora-claude-watch".into())
        .spawn(move || {
            let Some(home) = dirs::home_dir() else {
                return;
            };
            let projects = home.join(".claude").join("projects");
            if !projects.is_dir() {
                return;
            }

            let mut offsets: HashMap<PathBuf, u64> = HashMap::new();
            let (tx, rx) = std::sync::mpsc::channel();
            let mut watcher: RecommendedWatcher = match notify::recommended_watcher(move |res| {
                let _ = tx.send(res);
            }) {
                Ok(w) => w,
                Err(_) => return,
            };
            if watcher.watch(&projects, RecursiveMode::Recursive).is_err() {
                return;
            }

            while !shutdown.load(Ordering::Relaxed) {
                match rx.recv_timeout(Duration::from_millis(400)) {
                    Ok(Ok(event)) => {
                        if matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_)) {
                            for path in event.paths {
                                if path.extension().and_then(|s| s.to_str()) == Some("jsonl") {
                                    tail_claude_jsonl(&path, &mut offsets, &store, &wakeup);
                                }
                            }
                        }
                    }
                    Ok(Err(_)) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .ok();
}

fn tail_claude_jsonl(
    path: &Path,
    offsets: &mut HashMap<PathBuf, u64>,
    store: &Arc<Mutex<AuroraStore>>,
    wakeup: &Arc<dyn Fn() + Send + Sync>,
) {
    let Ok(mut file) = File::open(path) else {
        return;
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return;
    };
    let prev = offsets.get(path).copied().unwrap_or(0);
    let start = if len < prev { 0 } else { prev };
    if file.seek(SeekFrom::Start(start)).is_err() {
        return;
    }

    let session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("claude")
        .to_string();

    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let mut latest = None;
    while let Ok(n) = reader.read_line(&mut line) {
        if n == 0 {
            break;
        }
        if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
            let kind = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
            match kind {
                "user" => {
                    latest = Some(AuroraEvent {
                        harness: "claude".to_string(),
                        session_id: session_id.clone(),
                        status: SessionStatus::Running,
                        subagent_count: 0,
                        label: "ACTIVE".to_string(),
                        is_error: false,
                        pulse: true,
                    });
                }
                "assistant" => {
                    let has_tool_use = v
                        .get("message")
                        .and_then(|m| m.get("content"))
                        .and_then(|c| c.as_array())
                        .map(|arr| {
                            arr.iter().any(|item| {
                                item.get("type").and_then(|t| t.as_str()) == Some("tool_use")
                            })
                        })
                        .unwrap_or(false);
                    latest = Some(AuroraEvent {
                        harness: "claude".to_string(),
                        session_id: session_id.clone(),
                        status: if has_tool_use {
                            SessionStatus::Running
                        } else {
                            SessionStatus::Idle
                        },
                        subagent_count: 0,
                        label: if has_tool_use {
                            "TOOL".to_string()
                        } else {
                            "READY".to_string()
                        },
                        is_error: false,
                        pulse: has_tool_use,
                    });
                }
                _ => {}
            }
        }
        line.clear();
    }
    offsets.insert(path.to_path_buf(), len);

    if let Some(ev) = latest {
        if let Ok(mut g) = store.lock() {
            g.apply_event(ev);
        }
        wakeup();
    }
}

pub fn run_hook() -> i32 {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    if let Some(ev) = process_hook_payload(&input) {
        let _ = send_udp_event(&ev);
    }
    println!("{{}}");
    0
}

pub fn process_hook_payload(raw: &str) -> Option<AuroraEvent> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let ev_name = v
        .get("hook_event_name")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let session_id = v
        .get("session_id")
        .and_then(|x| x.as_str())
        .unwrap_or("claude-default")
        .to_string();

    let tool = v
        .get("tool_name")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();

    match ev_name {
        "SessionStart" => Some(AuroraEvent {
            harness: "claude".to_string(),
            session_id,
            status: SessionStatus::Idle,
            subagent_count: 0,
            label: "CONNECTED".to_string(),
            is_error: false,
            pulse: true,
        }),
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" => Some(AuroraEvent {
            harness: "claude".to_string(),
            session_id,
            status: SessionStatus::Running,
            subagent_count: 0,
            label: if tool.is_empty() {
                "ACTIVE".to_string()
            } else {
                tool.to_uppercase()
            },
            is_error: false,
            pulse: true,
        }),
        "SubagentStart" => Some(AuroraEvent {
            harness: "claude".to_string(),
            session_id,
            status: SessionStatus::Running,
            subagent_count: 1,
            label: "SUBAGENT".to_string(),
            is_error: false,
            pulse: true,
        }),
        "SubagentStop" => Some(AuroraEvent {
            harness: "claude".to_string(),
            session_id,
            status: SessionStatus::Running,
            subagent_count: 0,
            label: "SYNTHESIS".to_string(),
            is_error: false,
            pulse: true,
        }),
        "Notification" => {
            let ntype = v
                .get("notification_type")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let needs_input = matches!(
                ntype,
                "permission_prompt" | "elicitation_dialog" | "idle_prompt"
            ) || ntype.is_empty();
            Some(AuroraEvent {
                harness: "claude".to_string(),
                session_id,
                status: if needs_input {
                    SessionStatus::Intervention
                } else {
                    SessionStatus::Running
                },
                subagent_count: 0,
                label: "PERMISSION".to_string(),
                is_error: false,
                pulse: true,
            })
        }
        "Stop" => Some(AuroraEvent {
            harness: "claude".to_string(),
            session_id,
            status: SessionStatus::Idle,
            subagent_count: 0,
            label: "READY".to_string(),
            is_error: false,
            pulse: false,
        }),
        _ => None,
    }
}

pub fn install_hooks(exe_path: &Path, print_only: bool) -> Result<(), String> {
    let cmd = format!("\"{}\" hook claude", exe_path.to_string_lossy());
    let hook_entry = json!([{ "hooks": [{ "type": "command", "command": cmd, "timeout": 5 }] }]);
    let hooks_obj = json!({
        "SessionStart": hook_entry,
        "UserPromptSubmit": hook_entry,
        "PreToolUse": [{ "matcher": "*", "hooks": [{ "type": "command", "command": cmd, "timeout": 5 }] }],
        "PostToolUse": [{ "matcher": "*", "hooks": [{ "type": "command", "command": cmd, "timeout": 5 }] }],
        "Notification": hook_entry,
        "SubagentStart": hook_entry,
        "SubagentStop": hook_entry,
        "Stop": hook_entry
    });

    if print_only {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "hooks": hooks_obj }))
                .map_err(|e| e.to_string())?
        );
        return Ok(());
    }

    let home = dirs::home_dir().ok_or_else(|| "cannot resolve home directory".to_string())?;
    let settings_path = home.join(".claude").join("settings.json");
    if let Some(parent) = settings_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let mut root = if settings_path.exists() {
        let raw = fs::read_to_string(&settings_path).map_err(|e| e.to_string())?;
        serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
    };

    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| "settings.json must be a JSON object".to_string())?;
    let hooks_map = root_obj
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| "settings.json .hooks must be an object".to_string())?;

    if let Some(src) = hooks_obj.as_object() {
        for (k, v) in src {
            hooks_map.insert(k.clone(), v.clone());
        }
    }

    let out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    fs::write(&settings_path, format!("{out}\n")).map_err(|e| e.to_string())?;
    println!("Installed Aurora hooks in {}", settings_path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_events() {
        let ev = process_hook_payload(
            r#"{"hook_event_name":"Notification","session_id":"s1","notification_type":"permission_prompt"}"#,
        )
        .unwrap();
        assert_eq!(ev.status, SessionStatus::Intervention);

        let sub = process_hook_payload(
            r#"{"hook_event_name":"SubagentStart","session_id":"s1"}"#,
        )
        .unwrap();
        assert_eq!(sub.subagent_count, 1);

        let stop = process_hook_payload(
            r#"{"hook_event_name":"Stop","session_id":"s1"}"#,
        )
        .unwrap();
        assert_eq!(stop.status, SessionStatus::Idle);
    }
}
