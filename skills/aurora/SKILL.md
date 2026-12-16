---
name: aurora
description: >-
  Install, configure, launch, and control the Aurora northern-lights screen
  overlay for AI agent harnesses (Antigravity, Claude Code, Gemini CLI, and
  custom workflows). Use when the user asks to install Aurora from GitHub,
  connect agent hooks, toggle HUD/spectrum/size/placement, enable login
  auto-start, or emit custom status pulses.
---

# Aurora

Aurora is a native Rust + `wgpu` screen-edge northern-lights overlay that
visualizes live AI agent states (`idle`, `active`, `synthesis`, `intervention`).

## 1. Install Aurora (Non-Interactive)

First check if `aurora` is already on `PATH` or at `~/.local/bin/aurora`:

```bash
command -v aurora || [ -x "$HOME/.local/bin/aurora" ]
```

If not installed:

- **macOS / Linux:**
  ```bash
  curl -fsSL https://raw.githubusercontent.com/danielzabotti/aurora/main/install.sh | sh -s -- --hooks --service
  ```
- **Windows (PowerShell):**
  ```powershell
  $env:AURORA_HOOKS = "1"
  $env:AURORA_SERVICE = "1"
  irm https://raw.githubusercontent.com/danielzabotti/aurora/main/install.ps1 | iex
  ```
- **Fallback from source (if Rust/Cargo is installed and release asset is unavailable):**
  ```bash
  cargo install --git https://github.com/danielzabotti/aurora.git --locked
  aurora install all --detected
  aurora service install
  ```

Verify the binary without triggering interactive prompts:

```bash
aurora --version
aurora status || true
```

## 2. Connect Agent Harnesses & Auto-Start

- **Wire lifecycle hooks for all detected harnesses** (`~/.gemini/config/hooks.json`, `~/.claude/settings.json`, `~/.gemini/settings.json`):
  ```bash
  aurora install all --detected
  ```
- **Wire a specific harness** (or preview JSON with `--print` first):
  ```bash
  aurora install antigravity
  aurora install claude
  aurora install gemini
  ```
- **Enable / disable login auto-start** (macOS `LaunchAgent`, Linux `systemd --user`, Windows `HKCU\...\Run`):
  ```bash
  aurora service install
  aurora service status
  aurora service uninstall
  ```
- **Start manually in the background** (if not using `aurora service install`):
  ```bash
  nohup aurora >/dev/null 2>&1 &
  ```

## 3. Control the Live Overlay

All control subcommands talk to the running overlay on `127.0.0.1:47832` (and persist placement/size/HUD/legend preferences offline if stopped):

```bash
aurora status
aurora placement <bottom|top|left|right>
aurora size --width 70 --height 100 --glow 100
aurora size --reset
aurora hud <on|off|toggle>
aurora spectrum <on|off|toggle>
aurora demo <on|off|toggle>
aurora config <on|off|toggle>
aurora quit
```

## 4. Emit Custom Status Events

Scripts or custom agents can drive Aurora via CLI, UDP (`127.0.0.1:47831`), or HTTP (`127.0.0.1:47832`):

```bash
aurora emit active --harness custom --session job1 --label "TESTS"
aurora emit synthesis --harness swarm --session job1 --agents 4 --label "SWARM"
aurora emit intervention --harness custom --session job1 --label "CONFIRM"
aurora emit idle --harness custom --session job1
```
