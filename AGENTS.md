# Aurora — Agent Instructions (`AGENTS.md`)

This file serves two audiences:
1. **AI agents installing or operating Aurora** from `https://github.com/danielzabotti/aurora` on a user's machine.
2. **AI agents developing or releasing Aurora** inside this repository.

---

## 1. Autonomous Installation Runbook (For Agents)

If a user asks you to install Aurora from GitHub, run the non-interactive installer for their OS. It downloads the release binary (verifying SHA256), strips OS quarantine attributes (macOS `com.apple.quarantine` + ad-hoc `codesign`; Windows `Unblock-File`), wires detected harness hooks, and installs the login auto-start service.

### macOS & Linux

```bash
curl -fsSL https://raw.githubusercontent.com/danielzabotti/aurora/main/install.sh | sh -s -- --hooks --service
```

- Installs to `~/.local/bin/aurora` (override with `--dir <path>`).
- Pass `--start` instead of `--service` if the user only wants a background run for the current session without login auto-start.
- If `aurora` is not yet on `PATH` in the current shell, invoke `"$HOME/.local/bin/aurora"`.
- If the GitHub Release asset does not exist yet and `cargo` is available, `install.sh` automatically falls back to `cargo install --git https://github.com/danielzabotti/aurora.git --locked`.

### Windows (PowerShell)

```powershell
$env:AURORA_HOOKS = "1"
$env:AURORA_SERVICE = "1"
irm https://raw.githubusercontent.com/danielzabotti/aurora/main/install.ps1 | iex
```

### Verification

```bash
aurora --version
aurora service status
aurora status
```

`aurora status` returns JSON from `http://127.0.0.1:47832/v1/status` when the overlay is running.

### Installing the Skill / Antigravity Plugin

- **Cross-agent skill (`skills/aurora/SKILL.md`):**
  ```bash
  npx skills add danielzabotti/aurora
  ```
- **Antigravity plugin (`plugin.json`):**
  ```bash
  git clone https://github.com/danielzabotti/aurora.git ~/.gemini/config/plugins/aurora
  ```

---

## 2. Repository Architecture & Development Guide

### Tech Stack
- **Language:** Rust (edition 2021)
- **Windowing / GPU:** `winit` 0.30 + `wgpu` 24 (WGSL shaders, Metal / DX12 / Vulkan / GL)
- **IPC:** UDP (`127.0.0.1:47831`) for `<0.5ms` hook event fire-and-forget + HTTP (`127.0.0.1:47832`) for `/v1/status`, `/v1/events`, `/v1/control`

### Module Map
- [src/main.rs](src/main.rs) — CLI router (`run`, `hook`, `emit`, `hud`, `spectrum`, `placement`, `demo`, `config`, `size`, `status`, `quit`, `install`, `uninstall`, `service`, `--version`)
- [src/overlay.rs](src/overlay.rs) — Transparent click-through edge-anchored window, macOS menu bar tray, hover-to-hide detection, slider drag handling
- [src/renderer.rs](src/renderer.rs) & [src/shader.wgsl](src/shader.wgsl) — `wgpu` pipeline, smooth phase integration, 4-state aurora spectrum + HUD/legend/config card rendering
- [src/ui.rs](src/ui.rs) & [src/font.rs](src/font.rs) — In-shader / CPU bitmap HUD, Status Spectrum legend, interactive size slider & placement pills
- [src/state.rs](src/state.rs) — Multi-session state machine (`Idle`, `Running`, `Synthesis`, `Intervention`), 20s inactivity dimming
- [src/config.rs](src/config.rs) — Persistent JSON preferences (`~/.config/aurora/config.json` or `%APPDATA%\aurora\config.json`)
- [src/ipc.rs](src/ipc.rs) — Localhost UDP + HTTP server and CLI client helpers
- [src/service.rs](src/service.rs) — Login auto-start (`LaunchAgent` on macOS, `systemd --user` on Linux, `HKCU\...\Run` on Windows)
- [src/harnesses/](src/harnesses/) — Passive watchers + hook handlers & non-destructive JSON installers for `antigravity`, `claude`, and `gemini`

### Commands

```bash
cargo fmt --all
cargo test --locked
cargo build --release
```

On Linux, `winit` / `wgpu` requires X11/Wayland development headers (`pkg-config libx11-dev libxcursor-dev libxrandr-dev libxi-dev libxkbcommon-dev libwayland-dev`).

### Guardrails for Code Changes
1. **Strict protojson for Antigravity hooks:** `aurora hook antigravity` (`src/harnesses/antigravity.rs`) must only emit valid protojson (`{}` or `{"decision":"allow_stop"}`) on `stdout` — never print debug text to `stdout` in hook mode.
2. **Non-destructive hook installation:** `claude.rs` and `gemini.rs` merge into `settings.json` preserving unrelated user hooks, and `antigravity.rs` keys under `"aurora-status"`. Unit tests must only mutate in-memory `serde_json::Value` objects — never touch `$HOME/.claude` or `$HOME/.gemini`.
3. **macOS arm64 binary replacement:** Never overwrite an existing signed Mach-O binary inode in place; always unlink (`rm -f`) before moving the replacement binary so the kernel vnode signature cache does not `SIGKILL` the process.
4. **Antigravity plugin manifest (`plugin.json`):** Only use documented top-level fields (`name`, `displayName`, `version`, `description`, `logo`, `author`, `homepage`, `repository`, `suggestedPrompts`, `disabled`). Validate changes with:
   ```bash
   agy plugin validate . --strict --json
   ```

### Releasing a New Version
1. Bump `version` in `Cargo.toml` and `plugin.json` (and update `Cargo.lock` via `cargo check`).
2. Commit on `main`, tag `git tag -a vX.Y.Z -m "Aurora vX.Y.Z"`, and push both `main` and the tag.
3. **Local parallel release (recommended when GitHub macOS runners are backed up):** Run `./scripts/release-local.sh vX.Y.Z` on macOS (with Docker Desktop running and `gh` authenticated) to compile all 5 targets in parallel, package everything into `dist/`, generate `.sha256` + `SHA256SUMS.txt`, and upload directly via `gh release`.
4. **GitHub Actions release:** `.github/workflows/release.yml` builds all 5 platform targets (`aarch64-apple-darwin` + `x86_64-apple-darwin` in one macOS job, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`), signs macOS binaries, generates `.sha256` + `SHA256SUMS.txt`, and publishes the GitHub Release.
