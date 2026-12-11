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
        }),
        "BeforeAgent" | "BeforeModel" | "BeforeTool" | "AfterTool" => Some(AuroraEvent {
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
        }),
        "Notification" => Some(AuroraEvent {
            harness: "gemini".to_string(),
            session_id,
            status: SessionStatus::Intervention,
            subagent_count: 0,
            label: "ATTENTION".to_string(),
            is_error: false,
            pulse: true,
        }),
        "AfterAgent" | "SessionEnd" => Some(AuroraEvent {
            harness: "gemini".to_string(),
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
    let cmd = format!("\"{}\" hook gemini", exe_path.to_string_lossy());
    let entry = json!([{ "hooks": [{ "name": "aurora-status", "type": "command", "command": cmd, "timeout": 5000 }] }]);
    let hooks_obj = json!({
        "SessionStart": entry,
        "BeforeAgent": entry,
        "BeforeTool": [{ "matcher": "*", "hooks": [{ "name": "aurora-status", "type": "command", "command": cmd, "timeout": 5000 }] }],
        "AfterTool": [{ "matcher": "*", "hooks": [{ "name": "aurora-status", "type": "command", "command": cmd, "timeout": 5000 }] }],
        "Notification": entry,
        "AfterAgent": entry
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
    fn parses_gemini_events() {
        let ev = process_hook_payload(
            r#"{"hook_event_name":"BeforeTool","session_id":"g1","tool_name":"shell"}"#,
        )
        .unwrap();
        assert_eq!(ev.status, SessionStatus::Running);
        assert_eq!(ev.label, "SHELL");

        let notif = process_hook_payload(
            r#"{"hook_event_name":"Notification","session_id":"g1"}"#,
        )
        .unwrap();
        assert_eq!(notif.status, SessionStatus::Intervention);

        let end = process_hook_payload(
            r#"{"hook_event_name":"AfterAgent","session_id":"g1"}"#,
        )
        .unwrap();
        assert_eq!(end.status, SessionStatus::Idle);
    }
}
