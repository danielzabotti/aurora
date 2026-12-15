use crate::ipc::http_get_status;
use std::path::Path;

#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::fs;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::path::PathBuf;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
use std::process::Command;

#[cfg(target_os = "macos")]
const LAUNCH_AGENT_LABEL: &str = "tech.zablabs.aurora";
#[cfg(target_os = "windows")]
const WINDOWS_RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(target_os = "windows")]
const WINDOWS_RUN_VALUE: &str = "Aurora";

pub fn run_service_cmd(args: &[String]) -> i32 {
    match args.first().map(|s| s.as_str()) {
        Some("install") => {
            let exe = match std::env::current_exe() {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("Cannot resolve aurora binary path: {e}");
                    return 1;
                }
            };
            match install_service(&exe, &args[1..]) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("Service install failed: {e}");
                    1
                }
            }
        }
        Some("uninstall") => match uninstall_service() {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("Service uninstall failed: {e}");
                1
            }
        },
        Some("status") => service_status(),
        _ => {
            eprintln!("Usage: aurora service <install [overlay-flags...]|uninstall|status>");
            2
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(any(target_os = "linux", test))]
fn systemd_quote_arg(arg: &str) -> String {
    let escaped = arg
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    if escaped.is_empty() || escaped.contains(char::is_whitespace) || escaped.contains('"') {
        format!("\"{escaped}\"")
    } else {
        escaped
    }
}

#[cfg(any(target_os = "macos", test))]
pub fn build_macos_plist(exe: &Path, extra_args: &[String], log_path: &Path) -> String {
    let mut program_args = String::new();
    program_args.push_str(&format!(
        "        <string>{}</string>\n",
        xml_escape(&exe.to_string_lossy())
    ));
    for arg in extra_args {
        program_args.push_str(&format!("        <string>{}</string>\n", xml_escape(arg)));
    }

    let log_escaped = xml_escape(&log_path.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>tech.zablabs.aurora</string>
    <key>ProgramArguments</key>
    <array>
{program_args}    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <false/>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>StandardOutPath</key>
    <string>{log_escaped}</string>
    <key>StandardErrorPath</key>
    <string>{log_escaped}</string>
</dict>
</plist>
"#
    )
}

#[cfg(any(target_os = "linux", test))]
pub fn build_linux_systemd_unit(exe: &Path, extra_args: &[String]) -> String {
    let mut exec_parts = Vec::with_capacity(1 + extra_args.len());
    exec_parts.push(systemd_quote_arg(&exe.to_string_lossy()));
    for arg in extra_args {
        exec_parts.push(systemd_quote_arg(arg));
    }
    let exec_start = exec_parts.join(" ");

    format!(
        "[Unit]\n\
         Description=Aurora AI Agent Status Overlay\n\
         After=graphical-session.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={exec_start}\n\
         Restart=on-failure\n\
         RestartSec=3\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

#[cfg(target_os = "macos")]
fn macos_paths() -> Result<(PathBuf, PathBuf), String> {
    let home = dirs::home_dir().ok_or_else(|| "cannot resolve home directory".to_string())?;
    let plist = home
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{LAUNCH_AGENT_LABEL}.plist"));
    let log = home.join("Library").join("Logs").join("aurora.log");
    Ok((plist, log))
}

#[cfg(target_os = "macos")]
fn install_service(exe: &Path, extra_args: &[String]) -> Result<(), String> {
    let (plist_path, log_path) = macos_paths()?;
    if let Some(parent) = plist_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    if plist_path.exists() {
        let _ = Command::new("launchctl")
            .arg("unload")
            .arg("-w")
            .arg(&plist_path)
            .output();
    }

    let plist_body = build_macos_plist(exe, extra_args, &log_path);
    fs::write(&plist_path, plist_body).map_err(|e| e.to_string())?;

    let status = Command::new("launchctl")
        .arg("load")
        .arg("-w")
        .arg(&plist_path)
        .status()
        .map_err(|e| format!("failed to run launchctl: {e}"))?;

    if !status.success() {
        return Err(format!("launchctl load exited with status {status}"));
    }

    println!(
        "Installed and loaded macOS LaunchAgent at {}",
        plist_path.display()
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn uninstall_service() -> Result<(), String> {
    let (plist_path, _) = macos_paths()?;
    if !plist_path.exists() {
        println!(
            "LaunchAgent not installed (no file at {})",
            plist_path.display()
        );
        return Ok(());
    }

    let _ = Command::new("launchctl")
        .arg("unload")
        .arg("-w")
        .arg(&plist_path)
        .output();
    fs::remove_file(&plist_path).map_err(|e| e.to_string())?;
    println!("Uninstalled macOS LaunchAgent ({})", plist_path.display());
    Ok(())
}

#[cfg(target_os = "macos")]
fn service_status() -> i32 {
    let Ok((plist_path, _)) = macos_paths() else {
        eprintln!("Cannot resolve home directory");
        return 1;
    };
    let installed = plist_path.exists();
    let running = http_get_status().is_ok();
    println!(
        "{{\"platform\":\"macos\",\"service_installed\":{},\"path\":\"{}\",\"running\":{}}}",
        installed,
        plist_path.display(),
        running
    );
    0
}

#[cfg(target_os = "linux")]
fn linux_unit_path() -> Result<PathBuf, String> {
    let base = dirs::config_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
        .ok_or_else(|| "cannot resolve config directory".to_string())?;
    Ok(base.join("systemd").join("user").join("aurora.service"))
}

#[cfg(target_os = "linux")]
fn install_service(exe: &Path, extra_args: &[String]) -> Result<(), String> {
    let unit_path = linux_unit_path()?;
    if let Some(parent) = unit_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let unit_body = build_linux_systemd_unit(exe, extra_args);
    fs::write(&unit_path, unit_body).map_err(|e| e.to_string())?;

    match Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status()
    {
        Ok(s) if s.success() => {
            let enable = Command::new("systemctl")
                .args(["--user", "enable", "--now", "aurora.service"])
                .status();
            match enable {
                Ok(es) if es.success() => {
                    println!(
                        "Installed and enabled systemd user service at {}",
                        unit_path.display()
                    );
                }
                Ok(es) => {
                    eprintln!(
                        "Wrote {} (systemctl enable exited with {es}; start manually in a graphical session)",
                        unit_path.display()
                    );
                }
                Err(e) => {
                    eprintln!("Wrote {} (systemctl unavailable: {e})", unit_path.display());
                }
            }
        }
        Ok(_) | Err(_) => {
            println!(
                "Wrote systemd user unit at {} (systemctl --user not active in this session)",
                unit_path.display()
            );
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn uninstall_service() -> Result<(), String> {
    let unit_path = linux_unit_path()?;
    let _ = Command::new("systemctl")
        .args(["--user", "disable", "--now", "aurora.service"])
        .output();
    if unit_path.exists() {
        fs::remove_file(&unit_path).map_err(|e| e.to_string())?;
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .output();
        println!("Removed systemd user service ({})", unit_path.display());
    } else {
        println!(
            "Systemd user service not installed ({})",
            unit_path.display()
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn service_status() -> i32 {
    let Ok(unit_path) = linux_unit_path() else {
        eprintln!("Cannot resolve config directory");
        return 1;
    };
    let installed = unit_path.exists();
    let running = http_get_status().is_ok();
    println!(
        "{{\"platform\":\"linux\",\"service_installed\":{},\"path\":\"{}\",\"running\":{}}}",
        installed,
        unit_path.display(),
        running
    );
    0
}

#[cfg(target_os = "windows")]
fn format_windows_run_command(exe: &Path, extra_args: &[String]) -> String {
    let mut cmd = format!("\"{}\"", exe.to_string_lossy());
    for arg in extra_args {
        if arg.contains(char::is_whitespace) {
            cmd.push_str(&format!(" \"{}\"", arg.replace('"', "\\\"")));
        } else {
            cmd.push(' ');
            cmd.push_str(arg);
        }
    }
    cmd
}

#[cfg(target_os = "windows")]
fn install_service(exe: &Path, extra_args: &[String]) -> Result<(), String> {
    let run_cmd = format_windows_run_command(exe, extra_args);
    let status = Command::new("reg")
        .args([
            "add",
            WINDOWS_RUN_KEY,
            "/v",
            WINDOWS_RUN_VALUE,
            "/t",
            "REG_SZ",
            "/d",
            &run_cmd,
            "/f",
        ])
        .status()
        .map_err(|e| format!("failed to run reg.exe: {e}"))?;
    if !status.success() {
        return Err(format!("reg add exited with status {status}"));
    }

    if http_get_status().is_err() {
        let _ = Command::new(exe).args(extra_args).spawn();
    }
    println!("Installed Windows startup entry under {WINDOWS_RUN_KEY}\\{WINDOWS_RUN_VALUE}");
    Ok(())
}

#[cfg(target_os = "windows")]
fn uninstall_service() -> Result<(), String> {
    let status = Command::new("reg")
        .args(["delete", WINDOWS_RUN_KEY, "/v", WINDOWS_RUN_VALUE, "/f"])
        .status()
        .map_err(|e| format!("failed to run reg.exe: {e}"))?;
    if status.success() {
        println!("Removed Windows startup entry {WINDOWS_RUN_KEY}\\{WINDOWS_RUN_VALUE}");
    } else {
        println!("Windows startup entry not present");
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn service_status() -> i32 {
    let installed = Command::new("reg")
        .args(["query", WINDOWS_RUN_KEY, "/v", WINDOWS_RUN_VALUE])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let running = http_get_status().is_ok();
    println!(
        "{{\"platform\":\"windows\",\"service_installed\":{},\"path\":\"{}\",\"running\":{}}}",
        installed, WINDOWS_RUN_KEY, running
    );
    0
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn install_service(_exe: &Path, _extra_args: &[String]) -> Result<(), String> {
    Err("service install is only supported on macOS, Linux, and Windows".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn uninstall_service() -> Result<(), String> {
    Err("service uninstall is only supported on macOS, Linux, and Windows".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn service_status() -> i32 {
    let running = http_get_status().is_ok();
    println!(
        "{{\"platform\":\"other\",\"service_installed\":false,\"running\":{}}}",
        running
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_macos_launch_agent_plist() {
        let exe = Path::new("/Users/a&b/.local/bin/aurora");
        let log = Path::new("/Users/a&b/Library/Logs/aurora.log");
        let args = vec!["--placement".to_string(), "top".to_string()];
        let plist = build_macos_plist(exe, &args, log);

        assert!(plist.contains("<string>tech.zablabs.aurora</string>"));
        assert!(plist.contains("<string>/Users/a&amp;b/.local/bin/aurora</string>"));
        assert!(plist.contains("<string>--placement</string>"));
        assert!(plist.contains("<string>top</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n    <true/>"));
        assert!(plist.contains("<string>/Users/a&amp;b/Library/Logs/aurora.log</string>"));
    }

    #[test]
    fn builds_valid_linux_systemd_unit() {
        let exe = Path::new("/home/user/.local/bin/aurora");
        let args = vec![
            "--hud".to_string(),
            "--placement".to_string(),
            "bottom".to_string(),
        ];
        let unit = build_linux_systemd_unit(exe, &args);

        assert!(unit.contains("ExecStart=/home/user/.local/bin/aurora --hud --placement bottom"));
        assert!(unit.contains("WantedBy=default.target"));

        let spaced_exe = Path::new("/opt/my tools/aurora");
        let unit_spaced = build_linux_systemd_unit(spaced_exe, &[]);
        assert!(unit_spaced.contains("ExecStart=\"/opt/my tools/aurora\""));
    }
}
