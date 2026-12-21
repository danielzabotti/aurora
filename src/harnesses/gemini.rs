use crate::ipc::send_udp_event;
use crate::state::{AuroraEvent, SessionStatus};
use serde_json::{json, Value};
use std::fs;
use std::io::Read;
use std::path::Path;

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
        .or_else(|| v.get("event"))
        .and_then(|x| x.as_str())
        .unwrap_or("");
    let session_id = v
        .get("session_id")
        .and_then(|x| x.as_str())
        .unwrap_or("gemini-default")
        .to_string();
    let tool = v
        .get("tool_name")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();

    match ev_name {
        "SessionStart" => Some(AuroraEvent {
            harness: "gemini".to_string(),
            session_id,
            status: SessionStatus::Idle,
            subagent_count: 0,
            label: "CONNECTED".to_string(),
            is_error: false,
            pulse: true,
            decay_secs: None,
        }),
        "BeforeTool" => {
            if matches!(tool.as_str(), "ask_user" | "ask_question" | "confirm") {
                Some(AuroraEvent {
                    harness: "gemini".to_string(),
                    session_id,
                    status: SessionStatus::Intervention,
                    subagent_count: 0,
                    label: "AWAITING INPUT".to_string(),
                    is_error: false,
                    pulse: true,
                    decay_secs: None,
                })
            } else {
                Some(AuroraEvent {
                    harness: "gemini".to_string(),
                    session_id,
                    status: SessionStatus::Running,
                    subagent_count: 0,
                    label: if tool.is_empty() {
                        "THINKING".to_string()
                    } else {
                        tool.to_uppercase()
                    },
                    is_error: false,
                    pulse: true,
                    decay_secs: None,
                })
            }
        }
        "BeforeAgent" | "BeforeModel" | "AfterTool" => Some(AuroraEvent {
            harness: "gemini".to_string(),
            session_id,
            status: SessionStatus::Running,
            subagent_count: 0,
            label: if tool.is_empty() {
                "THINKING".to_string()
            } else {
                tool.to_uppercase()
            },
            is_error: false,
            pulse: true,
            decay_secs: None,
        }),
        "Notification" => {
            let ntype = v.get("notification_type").and_then(|x| x.as_str());
            let label = if ntype == Some("ToolPermission") {
                "PERMISSION".to_string()
            } else {
                "ATTENTION".to_string()
            };
            Some(AuroraEvent {
                harness: "gemini".to_string(),
                session_id,
                status: SessionStatus::Intervention,
                subagent_count: 0,
                label,
                is_error: false,
                pulse: true,
                decay_secs: None,
            })
        }
        "AfterAgent" | "SessionEnd" => Some(AuroraEvent {
            harness: "gemini".to_string(),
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
    let cmd = format!("\"{}\" hook gemini", exe_path.to_string_lossy());
    let entry = json!([{ "hooks": [{ "name": "aurora-status", "type": "command", "command": cmd, "timeout": 5000 }] }]);
    let matched = json!([{ "matcher": "*", "hooks": [{ "name": "aurora-status", "type": "command", "command": cmd, "timeout": 5000 }] }]);
    json!({
        "SessionStart": entry,
        "BeforeAgent": entry,
        "BeforeTool": matched,
        "AfterTool": matched,
        "Notification": entry,
        "AfterAgent": entry
    })
}

fn is_aurora_gemini_entry(entry: &Value) -> bool {
    entry
        .get("hooks")
        .and_then(|h| h.as_array())
        .map(|arr| {
            arr.iter().any(|item| {
                let by_name = item.get("name").and_then(|n| n.as_str()) == Some("aurora-status");
                let by_cmd = item
                    .get("command")
                    .and_then(|c| c.as_str())
                    .map(|c| c.contains("hook gemini"))
                    .unwrap_or(false);
                by_name || by_cmd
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
            entries.retain(|entry| !is_aurora_gemini_entry(entry));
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
            arr.retain(|entry| !is_aurora_gemini_entry(entry));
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
    let settings_path = home.join(".gemini").join("settings.json");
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
    let settings_path = home.join(".gemini").join("settings.json");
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
    fn parses_gemini_events() {
        let ev = process_hook_payload(
            r#"{"hook_event_name":"BeforeTool","session_id":"g1","tool_name":"shell"}"#,
        )
        .unwrap();
        assert_eq!(ev.status, SessionStatus::Running);
        assert_eq!(ev.label, "SHELL");

        let notif = process_hook_payload(r#"{"hook_event_name":"Notification","session_id":"g1"}"#)
            .unwrap();
        assert_eq!(notif.status, SessionStatus::Intervention);
        assert_eq!(notif.label, "ATTENTION");

        let perm = process_hook_payload(
            r#"{"hook_event_name":"Notification","session_id":"g1","notification_type":"ToolPermission"}"#,
        )
        .unwrap();
        assert_eq!(perm.status, SessionStatus::Intervention);
        assert_eq!(perm.label, "PERMISSION");

        let ask = process_hook_payload(
            r#"{"hook_event_name":"BeforeTool","session_id":"g1","tool_name":"ask_user"}"#,
        )
        .unwrap();
        assert_eq!(ask.status, SessionStatus::Intervention);
        assert_eq!(ask.label, "AWAITING INPUT");

        let end =
            process_hook_payload(r#"{"hook_event_name":"AfterAgent","session_id":"g1"}"#).unwrap();
        assert_eq!(end.status, SessionStatus::Idle);
    }

    #[test]
    fn merges_and_removes_gemini_hooks_without_clobbering_existing() {
        let mut settings = json!({
            "hooks": {
                "BeforeTool": [
                    {
                        "matcher": "write_file",
                        "hooks": [{ "name": "formatter", "type": "command", "command": "/usr/local/bin/fmt" }]
                    }
                ]
            }
        });

        let exe = Path::new("/Users/test/.local/bin/aurora");
        merge_hooks_into_settings(&mut settings, exe).unwrap();
        merge_hooks_into_settings(&mut settings, exe).unwrap();

        let before_tool = settings["hooks"]["BeforeTool"].as_array().unwrap();
        assert_eq!(before_tool.len(), 2);
        assert_eq!(
            before_tool[0]["hooks"][0]["name"].as_str().unwrap(),
            "formatter"
        );
        assert_eq!(
            before_tool[1]["hooks"][0]["name"].as_str().unwrap(),
            "aurora-status"
        );

        assert!(remove_hooks_from_settings(&mut settings));
        let remaining = settings["hooks"]["BeforeTool"].as_array().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(
            remaining[0]["hooks"][0]["name"].as_str().unwrap(),
            "formatter"
        );
        assert!(settings["hooks"].get("AfterAgent").is_none());
        assert!(!remove_hooks_from_settings(&mut settings));
    }
}
