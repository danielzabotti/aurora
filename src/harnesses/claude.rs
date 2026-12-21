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
use std::time::{Duration, Instant, SystemTime};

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

            // Startup scan for recently modified Claude transcripts (last 30 minutes)
            let cutoff = SystemTime::now()
                .checked_sub(Duration::from_secs(30 * 60))
                .unwrap_or(SystemTime::UNIX_EPOCH);
            let mut recent_jsonl = Vec::new();
            collect_recent_jsonl(&projects, cutoff, &mut recent_jsonl);
            for path in recent_jsonl {
                tail_claude_jsonl(&path, &mut offsets, &store, &wakeup, true);
            }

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
                                    tail_claude_jsonl(&path, &mut offsets, &store, &wakeup, false);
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

fn collect_recent_jsonl(dir: &Path, cutoff: SystemTime, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_recent_jsonl(&path, cutoff, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("jsonl") {
            if let Ok(meta) = fs::metadata(&path) {
                if meta.modified().unwrap_or(SystemTime::UNIX_EPOCH) >= cutoff {
                    out.push(path);
                }
            }
        }
    }
}

fn tail_claude_jsonl(
    path: &Path,
    offsets: &mut HashMap<PathBuf, u64>,
    store: &Arc<Mutex<AuroraStore>>,
    wakeup: &Arc<dyn Fn() + Send + Sync>,
    tail_only_on_init: bool,
) {
    let Ok(mut file) = File::open(path) else {
        return;
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return;
    };
    let prev = offsets.get(path).copied().unwrap_or(0);
    let start = if tail_only_on_init && prev == 0 && len > 32768 {
        len.saturating_sub(32768)
    } else if len < prev {
        0
    } else {
        prev
    };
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

    if tail_only_on_init && start > 0 {
        let _ = reader.read_line(&mut line);
        line.clear();
    }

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
                        decay_secs: None,
                    });
                }
                "assistant" => {
                    let mut has_tool_use = false;
                    let mut input_tool: Option<&str> = None;
                    if let Some(arr) = v
                        .get("message")
                        .and_then(|m| m.get("content"))
                        .and_then(|c| c.as_array())
                    {
                        for item in arr {
                            if item.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                                has_tool_use = true;
                                let name = item.get("name").and_then(|n| n.as_str()).unwrap_or("");
                                if matches!(name, "AskUserQuestion" | "ExitPlanMode") {
                                    input_tool = Some(name);
                                }
                            }
                        }
                    }

                    latest = if let Some(name) = input_tool {
                        Some(AuroraEvent {
                            harness: "claude".to_string(),
                            session_id: session_id.clone(),
                            status: SessionStatus::Intervention,
                            subagent_count: 0,
                            label: if name == "ExitPlanMode" {
                                "PLAN REVIEW".to_string()
                            } else {
                                "AWAITING INPUT".to_string()
                            },
                            is_error: false,
                            pulse: true,
                            decay_secs: None,
                        })
                    } else {
                        Some(AuroraEvent {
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
                            decay_secs: None,
                        })
                    };
                }
                _ => {}
            }
        }
        line.clear();
    }
    offsets.insert(path.to_path_buf(), len);

    if let Some(ev) = latest {
        let mut applied = false;
        if let Ok(mut g) = store.lock() {
            // Do not let a delayed passive `assistant` tool_use entry clobber a fresh hook-set Intervention.
            let skip = if ev.status == SessionStatus::Running && ev.label == "TOOL" {
                let key = format!("claude:{}", ev.session_id);
                g.sessions
                    .get(&key)
                    .map(|sess| {
                        sess.status == SessionStatus::Intervention
                            && Instant::now().saturating_duration_since(sess.last_event_at)
                                < Duration::from_secs(5)
                    })
                    .unwrap_or(false)
            } else {
                false
            };
            if !skip {
                g.apply_event(ev);
                applied = true;
            }
        }
        if applied {
            wakeup();
        }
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
            decay_secs: None,
        }),
        "PreToolUse" => {
            if matches!(tool.as_str(), "AskUserQuestion" | "ExitPlanMode") {
                Some(AuroraEvent {
                    harness: "claude".to_string(),
                    session_id,
                    status: SessionStatus::Intervention,
                    subagent_count: 0,
                    label: if tool == "ExitPlanMode" {
                        "PLAN REVIEW".to_string()
                    } else {
                        "AWAITING INPUT".to_string()
                    },
                    is_error: false,
                    pulse: true,
                    decay_secs: None,
                })
            } else {
                Some(AuroraEvent {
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
                    decay_secs: None,
                })
            }
        }
        "PermissionRequest" => Some(AuroraEvent {
            harness: "claude".to_string(),
            session_id,
            status: SessionStatus::Intervention,
            subagent_count: 0,
            label: if tool.is_empty() {
                "PERMISSION".to_string()
            } else {
                format!("APPROVE {}", tool.to_uppercase())
            },
            is_error: false,
            pulse: true,
            decay_secs: None,
        }),
        "UserPromptSubmit" | "PostToolUse" => Some(AuroraEvent {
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
            decay_secs: None,
        }),
        "SubagentStart" => Some(AuroraEvent {
            harness: "claude".to_string(),
            session_id,
            status: SessionStatus::Running,
            subagent_count: 1,
            label: "SUBAGENT".to_string(),
            is_error: false,
            pulse: true,
            decay_secs: None,
        }),
        "SubagentStop" => Some(AuroraEvent {
            harness: "claude".to_string(),
            session_id,
            status: SessionStatus::Running,
            subagent_count: 0,
            label: "SYNTHESIS".to_string(),
            is_error: false,
            pulse: true,
            decay_secs: None,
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
                decay_secs: None,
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
            decay_secs: None,
        }),
        _ => None,
    }
}

fn build_aurora_hooks(exe_path: &Path) -> Value {
    let cmd = format!("\"{}\" hook claude", exe_path.to_string_lossy());
    let hook_entry = json!([{ "hooks": [{ "type": "command", "command": cmd, "timeout": 5 }] }]);
    let matched_entry =
        json!([{ "matcher": "*", "hooks": [{ "type": "command", "command": cmd, "timeout": 5 }] }]);
    json!({
        "SessionStart": hook_entry,
        "UserPromptSubmit": hook_entry,
        "PreToolUse": matched_entry,
        "PermissionRequest": matched_entry,
        "PostToolUse": matched_entry,
        "Notification": hook_entry,
        "SubagentStart": hook_entry,
        "SubagentStop": hook_entry,
        "Stop": hook_entry
    })
}

fn is_aurora_claude_entry(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|arr| {
            arr.iter().any(|item| {
                item.get("command")
                    .and_then(|c| c.as_str())
                    .map(|c| c.contains("hook claude"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

pub fn merge_hooks_into_settings(root: &mut Value, exe_path: &Path) -> Result<(), String> {
    let hooks_obj = build_aurora_hooks(exe_path);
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
            let mut entries = hooks_map
                .get(k)
                .and_then(|existing| existing.as_array())
                .cloned()
                .unwrap_or_default();
            entries.retain(|entry| !is_aurora_claude_entry(entry));
            if let Some(new_entries) = v.as_array() {
                entries.extend(new_entries.iter().cloned());
            }
            hooks_map.insert(k.clone(), Value::Array(entries));
        }
    }
    Ok(())
}

pub fn remove_hooks_from_settings(root: &mut Value) -> bool {
    let Some(root_obj) = root.as_object_mut() else {
        return false;
    };
    let Some(hooks_map) = root_obj.get_mut("hooks").and_then(|h| h.as_object_mut()) else {
        return false;
    };

    let mut changed = false;
    let mut empty_keys = Vec::new();
    for (k, v) in hooks_map.iter_mut() {
        if let Some(arr) = v.as_array_mut() {
            let before = arr.len();
            arr.retain(|entry| !is_aurora_claude_entry(entry));
            if arr.len() != before {
                changed = true;
            }
            if arr.is_empty() {
                empty_keys.push(k.clone());
            }
        }
    }
    for k in empty_keys {
        hooks_map.remove(&k);
    }
    if hooks_map.is_empty() {
        root_obj.remove("hooks");
    }
    changed
}

pub fn install_hooks(exe_path: &Path, print_only: bool) -> Result<(), String> {
    let hooks_obj = build_aurora_hooks(exe_path);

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

    merge_hooks_into_settings(&mut root, exe_path)?;

    let out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    fs::write(&settings_path, format!("{out}\n")).map_err(|e| e.to_string())?;
    println!("Installed Aurora hooks in {}", settings_path.display());
    Ok(())
}

pub fn uninstall_hooks() -> Result<(), String> {
    let home = dirs::home_dir().ok_or_else(|| "cannot resolve home directory".to_string())?;
    let settings_path = home.join(".claude").join("settings.json");
    if !settings_path.exists() {
        println!("No settings.json found at {}", settings_path.display());
        return Ok(());
    }
    let raw = fs::read_to_string(&settings_path).map_err(|e| e.to_string())?;
    let mut root: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if remove_hooks_from_settings(&mut root) {
        let out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
        fs::write(&settings_path, format!("{out}\n")).map_err(|e| e.to_string())?;
        println!("Removed Aurora hooks from {}", settings_path.display());
    } else {
        println!("Aurora hooks not present in {}", settings_path.display());
    }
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

        let perm = process_hook_payload(
            r#"{"hook_event_name":"PermissionRequest","session_id":"s1","tool_name":"Bash"}"#,
        )
        .unwrap();
        assert_eq!(perm.status, SessionStatus::Intervention);
        assert_eq!(perm.label, "APPROVE BASH");

        let ask = process_hook_payload(
            r#"{"hook_event_name":"PreToolUse","session_id":"s1","tool_name":"AskUserQuestion"}"#,
        )
        .unwrap();
        assert_eq!(ask.status, SessionStatus::Intervention);
        assert_eq!(ask.label, "AWAITING INPUT");

        let plan = process_hook_payload(
            r#"{"hook_event_name":"PreToolUse","session_id":"s1","tool_name":"ExitPlanMode"}"#,
        )
        .unwrap();
        assert_eq!(plan.status, SessionStatus::Intervention);
        assert_eq!(plan.label, "PLAN REVIEW");

        let sub = process_hook_payload(r#"{"hook_event_name":"SubagentStart","session_id":"s1"}"#)
            .unwrap();
        assert_eq!(sub.subagent_count, 1);

        let stop = process_hook_payload(r#"{"hook_event_name":"Stop","session_id":"s1"}"#).unwrap();
        assert_eq!(stop.status, SessionStatus::Idle);
    }

    #[test]
    fn merges_and_removes_claude_hooks_without_clobbering_existing() {
        let mut settings = json!({
            "hooks": {
                "PreToolUse": [
                    {
                        "matcher": "Bash",
                        "hooks": [{ "type": "command", "command": "/usr/local/bin/lint-check" }]
                    }
                ],
                "CustomEvent": [
                    { "hooks": [{ "type": "command", "command": "echo custom" }] }
                ]
            }
        });

        let exe = Path::new("/Users/test/.local/bin/aurora");
        merge_hooks_into_settings(&mut settings, exe).unwrap();
        // Idempotent second install should not duplicate Aurora entries
        merge_hooks_into_settings(&mut settings, exe).unwrap();

        let pre = settings["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 2);
        assert_eq!(
            pre[0]["hooks"][0]["command"].as_str().unwrap(),
            "/usr/local/bin/lint-check"
        );
        assert!(pre[1]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains("hook claude"));

        assert!(remove_hooks_from_settings(&mut settings));
        let pre_after = settings["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre_after.len(), 1);
        assert_eq!(
            pre_after[0]["hooks"][0]["command"].as_str().unwrap(),
            "/usr/local/bin/lint-check"
        );
        assert!(settings["hooks"].get("PermissionRequest").is_none());
        assert!(settings["hooks"].get("Stop").is_none());
        assert!(settings["hooks"].get("CustomEvent").is_some());
        assert!(!remove_hooks_from_settings(&mut settings));
    }
}
