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
use std::time::{Duration, SystemTime};

struct RootDef {
    harness: &'static str,
    dir_name: &'static str,
}

const ROOTS: &[RootDef] = &[
    RootDef {
        harness: "antigravity",
        dir_name: "antigravity",
    },
    RootDef {
        harness: "antigravity-ide",
        dir_name: "antigravity-ide",
    },
    RootDef {
        harness: "antigravity-cli",
        dir_name: "antigravity-cli",
    },
];

pub fn start_watcher(
    store: Arc<Mutex<AuroraStore>>,
    wakeup: Arc<dyn Fn() + Send + Sync>,
    shutdown: Arc<AtomicBool>,
) {
    std::thread::Builder::new()
        .name("aurora-agy-watch".into())
        .spawn(move || {
            let Some(home) = dirs::home_dir() else {
                return;
            };
            let gemini_dir = home.join(".gemini");
            let mut offsets: HashMap<PathBuf, u64> = HashMap::new();
            let mut subagents: HashMap<PathBuf, u32> = HashMap::new();
            let mut active_roots: Vec<(String, PathBuf)> = Vec::new();

            for r in ROOTS {
                let brain = gemini_dir.join(r.dir_name).join("brain");
                if brain.is_dir() {
                    active_roots.push((r.harness.to_string(), brain));
                }
            }

            if active_roots.is_empty() {
                return;
            }

            // Startup scan for recently modified transcripts (last 30 minutes)
            let cutoff = SystemTime::now()
                .checked_sub(Duration::from_secs(30 * 60))
                .unwrap_or(SystemTime::UNIX_EPOCH);

            for (harness, brain) in &active_roots {
                if let Ok(entries) = fs::read_dir(brain) {
                    for entry in entries.flatten() {
                        let tx_path = entry
                            .path()
                            .join(".system_generated")
                            .join("logs")
                            .join("transcript.jsonl");
                        if let Ok(meta) = fs::metadata(&tx_path) {
                            if meta.modified().unwrap_or(SystemTime::UNIX_EPOCH) >= cutoff {
                                process_transcript_growth(
                                    harness,
                                    &tx_path,
                                    &mut offsets,
                                    &mut subagents,
                                    &store,
                                    &wakeup,
                                    true,
                                );
                            }
                        }
                    }
                }
            }

            // Watch brain directories for live changes
            let (tx, rx) = std::sync::mpsc::channel();
            let mut watcher: RecommendedWatcher = match notify::recommended_watcher(move |res| {
                let _ = tx.send(res);
            }) {
                Ok(w) => w,
                Err(_) => return,
            };

            for (_, brain) in &active_roots {
                let _ = watcher.watch(brain, RecursiveMode::Recursive);
            }

            while !shutdown.load(Ordering::Relaxed) {
                match rx.recv_timeout(Duration::from_millis(300)) {
                    Ok(Ok(event)) => {
                        if matches!(
                            event.kind,
                            EventKind::Modify(_) | EventKind::Create(_)
                        ) {
                            for path in event.paths {
                                if path.file_name().and_then(|s| s.to_str())
                                    == Some("transcript.jsonl")
                                {
                                    let harness = classify_harness(&path, &active_roots);
                                    process_transcript_growth(
                                        &harness,
                                        &path,
                                        &mut offsets,
                                        &mut subagents,
                                        &store,
                                        &wakeup,
                                        false,
                                    );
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

fn classify_harness(path: &Path, roots: &[(String, PathBuf)]) -> String {
    for (name, root) in roots {
        if path.starts_with(root) {
            return name.clone();
        }
    }
    "antigravity".to_string()
}

fn extract_conv_id(tx_path: &Path) -> String {
    // <brain>/<conv-id>/.system_generated/logs/transcript.jsonl
    tx_path
        .ancestors()
        .nth(3)
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string()
}

fn process_transcript_growth(
    harness: &str,
    path: &Path,
    offsets: &mut HashMap<PathBuf, u64>,
    subagents: &mut HashMap<PathBuf, u32>,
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
    let start_pos = if tail_only_on_init && prev == 0 && len > 32768 {
        len.saturating_sub(32768)
    } else if len < prev {
        0
    } else {
        prev
    };

    if file.seek(SeekFrom::Start(start_pos)).is_err() {
        return;
    }

    let mut reader = BufReader::new(file);
    let mut line = String::new();
    let conv_id = extract_conv_id(path);
    let mut sub_count = subagents.get(path).copied().unwrap_or(0);
    let mut latest_event: Option<AuroraEvent> = None;

    // If seeking mid-line on initial tail, discard partial first line
    if tail_only_on_init && start_pos > 0 {
        let _ = reader.read_line(&mut line);
        line.clear();
    }

    while let Ok(n) = reader.read_line(&mut line) {
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            if let Some(ev) = parse_transcript_line(harness, &conv_id, trimmed, &mut sub_count) {
                latest_event = Some(ev);
            }
        }
        line.clear();
    }

    offsets.insert(path.to_path_buf(), len);
    subagents.insert(path.to_path_buf(), sub_count);

    if let Some(ev) = latest_event {
        if let Ok(mut g) = store.lock() {
            g.apply_event(ev);
        }
        wakeup();
    }
}

pub fn parse_transcript_line(
    harness: &str,
    conv_id: &str,
    line: &str,
    subagent_count: &mut u32,
) -> Option<AuroraEvent> {
    let v: Value = serde_json::from_str(line).ok()?;
    let line_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
    let source = v.get("source").and_then(|x| x.as_str()).unwrap_or("");

    if line_type == "USER_INPUT" {
        *subagent_count = 0;
        return Some(AuroraEvent {
            harness: harness.to_string(),
            session_id: conv_id.to_string(),
            status: SessionStatus::Running,
            subagent_count: 0,
            label: "THINKING".to_string(),
            is_error: false,
            pulse: true,
        });
    }

    if source == "MODEL" && line_type == "PLANNER_RESPONSE" {
        if let Some(calls) = v.get("tool_calls").and_then(|x| x.as_array()) {
            if !calls.is_empty() {
                let mut first_name = String::new();
                for call in calls {
                    let name = call.get("name").and_then(|x| x.as_str()).unwrap_or("");
                    if first_name.is_empty() && !name.is_empty() {
                        first_name = name.to_string();
                    }
                    if name == "ask_question" {
                        return Some(AuroraEvent {
                            harness: harness.to_string(),
                            session_id: conv_id.to_string(),
                            status: SessionStatus::Intervention,
                            subagent_count: *subagent_count,
                            label: "AWAITING INPUT".to_string(),
                            is_error: false,
                            pulse: true,
                        });
                    }
                    if matches!(name, "invoke_subagent" | "swarm" | "run_workflow") {
                        *subagent_count = (*subagent_count + 1).min(16);
                    }
                }
                return Some(AuroraEvent {
                    harness: harness.to_string(),
                    session_id: conv_id.to_string(),
                    status: SessionStatus::Running,
                    subagent_count: *subagent_count,
                    label: first_name.to_uppercase(),
                    is_error: false,
                    pulse: true,
                });
            }
        }

        // PLANNER_RESPONSE without tool_calls means model completed its turn
        *subagent_count = 0;
        return Some(AuroraEvent {
            harness: harness.to_string(),
            session_id: conv_id.to_string(),
            status: SessionStatus::Idle,
            subagent_count: 0,
            label: "READY".to_string(),
            is_error: false,
            pulse: false,
        });
    }

    if source == "MODEL" && line_type == "GENERIC" {
        return Some(AuroraEvent {
            harness: harness.to_string(),
            session_id: conv_id.to_string(),
            status: SessionStatus::Running,
            subagent_count: *subagent_count,
            label: "TOOL_DONE".to_string(),
            is_error: false,
            pulse: true,
        });
    }

    None
}

/// Handle `aurora hook antigravity`: reads hook payload on stdin, fires UDP event,
/// and prints strict protojson response on stdout.
pub fn run_hook() -> i32 {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let (event_opt, stdout_json) = process_hook_payload(&input);
    if let Some(ev) = event_opt {
        let _ = send_udp_event(&ev);
    }
    println!("{stdout_json}");
    0
}

pub fn process_hook_payload(raw: &str) -> (Option<AuroraEvent>, String) {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return (None, "{}".to_string());
    };

    let hook_event = v
        .get("hookEventName")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let conv_id = v
        .get("conversationId")
        .and_then(|x| x.as_str())
        .unwrap_or("default")
        .to_string();

    let transcript_path = v
        .get("transcriptPath")
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let harness = if transcript_path.contains("antigravity-ide") {
        "antigravity-ide"
    } else if transcript_path.contains("antigravity-cli") {
        "antigravity-cli"
    } else {
        "antigravity"
    };

    let cwd_label = v
        .get("cwd")
        .and_then(|x| x.as_str())
        .and_then(|p| Path::new(p).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    match hook_event {
        "SessionStart" => (
            Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id,
                status: SessionStatus::Idle,
                subagent_count: 0,
                label: cwd_label,
                is_error: false,
                pulse: true,
            }),
            "{}".to_string(),
        ),
        "PreInvocation" => (
            Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id,
                status: SessionStatus::Running,
                subagent_count: 0,
                label: if cwd_label.is_empty() {
                    "THINKING".to_string()
                } else {
                    cwd_label
                },
                is_error: false,
                pulse: true,
            }),
            "{}".to_string(),
        ),
        "PostInvocation" => (
            Some(AuroraEvent {
                harness: harness.to_string(),
                session_id: conv_id,
                status: SessionStatus::Running,
                subagent_count: 0,
                label: "INVOKED".to_string(),
                is_error: false,
                pulse: true,
            }),
            "{}".to_string(),
        ),
        "PostToolUse" => {
            let tool_name = v
                .get("toolCall")
                .and_then(|t| t.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("TOOL");
            let subagent_count = if matches!(tool_name, "invoke_subagent" | "swarm" | "run_workflow") {
                1
            } else {
                0
            };
            let status = if tool_name == "ask_question" {
                SessionStatus::Running
            } else {
                SessionStatus::Running
            };
            (
                Some(AuroraEvent {
                    harness: harness.to_string(),
                    session_id: conv_id,
                    status,
                    subagent_count,
                    label: tool_name.to_uppercase(),
                    is_error: false,
                    pulse: true,
                }),
                "{}".to_string(),
            )
        }
        "Stop" => {
            let reason = v
                .get("terminationReason")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let fully_idle = v.get("fullyIdle").and_then(|x| x.as_bool()).unwrap_or(true);
            let is_err = reason == "ERROR";
            let status = if is_err {
                SessionStatus::Intervention
            } else if fully_idle {
                SessionStatus::Idle
            } else {
                SessionStatus::Running
            };
            (
                Some(AuroraEvent {
                    harness: harness.to_string(),
                    session_id: conv_id,
                    status,
                    subagent_count: 0,
                    label: if is_err {
                        "ERROR".to_string()
                    } else {
                        cwd_label
                    },
                    is_error: is_err,
                    pulse: is_err,
                }),
                r#"{"decision":"allow_stop"}"#.to_string(),
            )
        }
        _ => (None, "{}".to_string()),
    }
}

pub fn hooks_file_path() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "cannot resolve home directory".to_string())?;
    Ok(home.join(".gemini").join("config").join("hooks.json"))
}

pub fn install_hooks(exe_path: &Path, print_only: bool) -> Result<(), String> {
    let exe_str = exe_path.to_string_lossy().to_string();
    let cmd = format!("\"{}\" hook antigravity", exe_str);

    let aurora_block = json!({
        "SessionStart": [{ "type": "command", "command": cmd, "timeout": 5 }],
        "PreInvocation": [{ "type": "command", "command": cmd, "timeout": 5 }],
        "PostToolUse": [{
            "matcher": "*",
            "hooks": [{ "type": "command", "command": cmd, "timeout": 5 }]
        }],
        "Stop": [{ "type": "command", "command": cmd, "timeout": 5 }]
    });

    if print_only {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "aurora-status": aurora_block }))
                .map_err(|e| e.to_string())?
        );
        return Ok(());
    }

    let path = hooks_file_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let mut root = if path.exists() {
        let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| json!({}))
    } else {
        json!({})
    };

    let obj = root
        .as_object_mut()
        .ok_or_else(|| "hooks.json root must be a JSON object".to_string())?;
    obj.insert("aurora-status".to_string(), aurora_block);

    let out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    fs::write(&path, format!("{out}\n")).map_err(|e| e.to_string())?;
    println!("Installed aurora-status hooks in {}", path.display());
    Ok(())
}

pub fn uninstall_hooks() -> Result<(), String> {
    let path = hooks_file_path()?;
    if !path.exists() {
        println!("No hooks.json found at {}", path.display());
        return Ok(());
    }
    let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut root: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if let Some(obj) = root.as_object_mut() {
        if obj.remove("aurora-status").is_some() {
            let out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
            fs::write(&path, format!("{out}\n")).map_err(|e| e.to_string())?;
            println!("Removed aurora-status hooks from {}", path.display());
        } else {
            println!("aurora-status hook not present in {}", path.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_transcript_lines_accurately() {
        let mut subs = 0;

        let u = parse_transcript_line(
            "antigravity",
            "c1",
            r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE"}"#,
            &mut subs,
        )
        .unwrap();
        assert_eq!(u.status, SessionStatus::Running);

        let ask = parse_transcript_line(
            "antigravity",
            "c1",
            r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"ask_question"}]}"#,
            &mut subs,
        )
        .unwrap();
        assert_eq!(ask.status, SessionStatus::Intervention);

        let sub = parse_transcript_line(
            "antigravity",
            "c1",
            r#"{"step_index":2,"source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"invoke_subagent"}]}"#,
            &mut subs,
        )
        .unwrap();
        assert_eq!(sub.status, SessionStatus::Running);
        assert_eq!(sub.subagent_count, 1);

        let generic = parse_transcript_line(
            "antigravity",
            "c1",
            r#"{"step_index":3,"source":"MODEL","type":"GENERIC","status":"DONE"}"#,
            &mut subs,
        )
        .unwrap();
        assert_eq!(generic.status, SessionStatus::Running);

        let done = parse_transcript_line(
            "antigravity",
            "c1",
            r#"{"step_index":4,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"All set"}"#,
            &mut subs,
        )
        .unwrap();
        assert_eq!(done.status, SessionStatus::Idle);
        assert_eq!(subs, 0);
    }

    #[test]
    fn hook_outputs_strict_protojson() {
        let (ev, out) = process_hook_payload(
            r#"{"hookEventName":"PreInvocation","conversationId":"abc","cwd":"/tmp/aurora"}"#,
        );
        assert_eq!(out, "{}");
        assert_eq!(ev.unwrap().status, SessionStatus::Running);

        let (ev2, out2) = process_hook_payload(
            r#"{"hookEventName":"PostToolUse","conversationId":"abc","toolCall":{"name":"run_command"}}"#,
        );
        assert_eq!(out2, "{}");
        assert_eq!(ev2.unwrap().status, SessionStatus::Running);

        let (ev3, out3) = process_hook_payload(
            r#"{"hookEventName":"Stop","conversationId":"abc","terminationReason":"NO_TOOL_CALL","fullyIdle":true}"#,
        );
        assert_eq!(out3, r#"{"decision":"allow_stop"}"#);
        assert_eq!(ev3.unwrap().status, SessionStatus::Idle);

        let (ev4, out4) = process_hook_payload(
            r#"{"hookEventName":"Stop","conversationId":"abc","terminationReason":"ERROR","fullyIdle":true}"#,
        );
        assert_eq!(out4, r#"{"decision":"allow_stop"}"#);
        assert_eq!(ev4.unwrap().status, SessionStatus::Intervention);
    }
}
