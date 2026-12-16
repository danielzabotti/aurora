<p align="center">
  <img src="./assets/mascot.png" alt="Aurora northern-lights mascot" width="160" />
</p>

<h1 align="center">Aurora</h1>
<h3 align="center">Know what your AI coding agents are doing — without switching windows.</h3>

<p align="center">
  <b>An ambient northern-lights glow along the edge of your screen for Claude Code, Antigravity, Gemini CLI, and custom agents.</b><br/>
  Stop alt-tabbing to check background terminals or other desktops: see in your peripheral vision when an agent is working, running a swarm, finished, or waiting on your approval.
</p>

<p align="center">
  🟦 <b>Cyan</b> Working &nbsp;·&nbsp;
  🟪 <b>Violet</b> Multi-Agent Swarm &nbsp;·&nbsp;
  🟧 <b>Amber</b> Needs Your Approval &nbsp;·&nbsp;
  🟩 <b>Emerald</b> Done <i>(fades after 20s)</i>
</p>

<p align="center">
  <sub>Click-through by default · Auto-hides on cursor hover · macOS, Linux &amp; Windows · Single native Rust + <code>wgpu</code> binary (zero WebView)</sub>
</p>

![Aurora screen-edge status overlay with telemetry HUD and Status Spectrum legend](./assets/screenshots/hero-hud-spectrum.png)

## Install with Your AI Agent

You can ask **Claude Code**, **Antigravity**, **Gemini CLI**, or **Cursor** to install and wire Aurora directly from GitHub:

> *"Install Aurora from `https://github.com/danielzabotti/aurora` following `AGENTS.md`, connect my agent hooks, and enable auto-start."*

Or install Aurora's reusable agent skill / Antigravity plugin:

```bash
# Install the cross-agent SKILL.md (Claude Code, Gemini CLI, Codex, Cursor, Antigravity)
npx skills add danielzabotti/aurora

# Or install as an Antigravity plugin (includes SKILL.md + plugin.json)
git clone https://github.com/danielzabotti/aurora.git ~/.gemini/config/plugins/aurora
```

See [AGENTS.md](./AGENTS.md) (and [CLAUDE.md](./CLAUDE.md)) for the full autonomous agent runbook.

## Screenshots

### Interactive Size Sliders & 4-Edge Placement

![Aurora Dimensions card with 4-edge placement pills and horizontal width and vertical height sliders over Processing Active aurora](./assets/screenshots/dimensions-slider.png)

### Status States & 20s Dimmed Idle Shimmer

| Healthy / Idle | Processing / Active |
| --- | --- |
| ![Aurora Healthy Idle emerald state with bottom telemetry HUD](./assets/screenshots/state-idle.png) | ![Aurora Processing Active cyan-cobalt state with bottom telemetry HUD](./assets/screenshots/state-active.png) |
| **Emerald (`#00F5A0` → `#059669`)** — Session connected & ready | **Mint-Cyan → Cobalt (`#00F5D4` → `#00BBF9`)** — Single agent active |

| Multi-Agent Synthesis | Intervention Required |
| --- | --- |
| ![Aurora Multi-Agent Synthesis indigo-violet-magenta state with vertical light pillars](./assets/screenshots/state-synthesis.png) | ![Aurora Intervention Required coral-orange to amber-gold attention pulse state](./assets/screenshots/state-intervention.png) |
| **Indigo → Violet → Magenta (`#4F46E5` → `#EC4899`)** — 2+ agents + light pillars | **Coral-Orange → Amber-Gold (`#F97316` → `#FACC15`)** — Awaiting user input |

![Aurora Healthy Idle 20-second dimmed 2px edge-bezel emerald shimmer](./assets/screenshots/state-idle-dimmed.png)

*After 20s of inactivity in **Healthy / Idle**, Aurora gently dims down to a non-intrusive 2px edge-bezel emerald shimmer.*

## Status Spectrum

| Visual State | Palette | Meaning |
| --- | --- | --- |
| **Healthy / Idle** | Emerald (`#00F5A0` → `#059669`) | Session connected; gently dims to a 2px edge-bezel shimmer after 20s of inactivity |
| **Processing / Active** | Mint-Cyan → Cobalt (`#00F5D4` → `#00BBF9`) | Single agent thinking or executing tools |
| **Multi-Agent Synthesis** | Indigo → Violet → Magenta (`#4F46E5` → `#EC4899`) + light pillars | 2+ concurrent agents or active subagents / swarms |
| **Intervention Required** | Coral-Orange → Amber-Gold (`#F97316` → `#FACC15`) | Agent awaiting user input/permission or stopped on error |

## Installation

### macOS & Linux (Prebuilt Binary, Quarantine-Free)

Installs the latest GitHub Release binary to `~/.local/bin/aurora`, verifies its SHA256 checksum, clears macOS Gatekeeper quarantine / ad-hoc signs, connects hooks for detected harnesses, and sets up login auto-start:

```bash
curl -fsSL https://raw.githubusercontent.com/danielzabotti/aurora/main/install.sh | sh -s -- --hooks --service
```

<details>
<summary>Installer options (binary-only, custom dir, current-session start)</summary>

```bash
# Install binary only (no hooks or login service)
curl -fsSL https://raw.githubusercontent.com/danielzabotti/aurora/main/install.sh | sh

# Install binary, wire detected hooks, and launch for the current session only
curl -fsSL https://raw.githubusercontent.com/danielzabotti/aurora/main/install.sh | sh -s -- --hooks --start

# Install a specific tag or build from source
curl -fsSL https://raw.githubusercontent.com/danielzabotti/aurora/main/install.sh | sh -s -- --version v0.1.0 --hooks
curl -fsSL https://raw.githubusercontent.com/danielzabotti/aurora/main/install.sh | sh -s -- --from-source --hooks
```

</details>

### Windows (PowerShell)

Downloads the prebuilt Windows binary, verifies SHA256, calls `Unblock-File` to remove SmartScreen quarantine, adds `%USERPROFILE%\.local\bin` to User `PATH`, wires detected hooks, and registers login startup:

```powershell
$env:AURORA_HOOKS = "1"; $env:AURORA_SERVICE = "1"; irm https://raw.githubusercontent.com/danielzabotti/aurora/main/install.ps1 | iex
```

*(Omit `$env:AURORA_HOOKS` / `$env:AURORA_SERVICE` for a binary-only install.)*

### Cargo / `cargo-binstall`

```bash
# Prebuilt binary via cargo-binstall
cargo binstall aurora --git https://github.com/danielzabotti/aurora

# Or compile from source (requires Rust toolchain + X11/Wayland headers on Linux)
cargo install --git https://github.com/danielzabotti/aurora.git --locked
```

## Quick Start & CLI Commands

```bash
# Run manually (or let `aurora service install` manage startup)
aurora

# Run with the optional Frame-1 bottom telemetry HUD bar, Status Spectrum legend, or top edge
aurora --hud
aurora --spectrum
aurora --placement top

# Open the interactive size & atmospheric glow sliders on startup
aurora --config

# Preview all 4 northern-lights states + dimmed idle mode
aurora --demo

# Live control, placement, size/glow sliders, legend & inspection
aurora config toggle
aurora placement <bottom|top|left|right>
aurora spectrum toggle
aurora size --width 60 --height 130 --glow 120
aurora size --reset
aurora hud toggle
aurora demo toggle
aurora status
aurora quit

# Emit custom events from any script or harness
aurora emit active --harness my-agent --label "RUNNING_TESTS"
aurora emit synthesis --harness swarm --agents 4 --label "SWARM"
aurora emit intervention --harness my-agent --label "CONFIRM"
aurora emit idle --harness my-agent
```

## Auto-Start on Login

```bash
# Register and start Aurora at login (macOS LaunchAgent / Linux systemd --user / Windows HKCU Run)
aurora service install

# Pass default overlay flags to the login service
aurora service install --placement top --hud

# Inspect or remove the login service
aurora service status
aurora service uninstall
```

## Connecting Agent Harnesses

```bash
# Auto-detect installed harnesses and install hooks (non-destructive merge)
aurora install all --detected

# Or install / inspect / remove individually
aurora install <antigravity|claude|gemini|all> [--print]
aurora uninstall <antigravity|claude|gemini|all>
```

### Antigravity / Antigravity IDE / Antigravity CLI
1. **Zero-config passive watching** works automatically on startup across `~/.gemini/antigravity/brain`, `~/.gemini/antigravity-ide/brain`, and `~/.gemini/antigravity-cli/brain`.
2. **Optional zero-latency lifecycle hooks** (`~/.gemini/config/hooks.json`) via `aurora install antigravity`.

### Claude Code
- Passive watcher tails `~/.claude/projects/**/*.jsonl` automatically.
- Optional hooks (`~/.claude/settings.json`) via `aurora install claude` (merges cleanly alongside any existing hooks).

### Gemini CLI
- Install hooks (`~/.gemini/settings.json`) via `aurora install gemini`.

### Custom Webhooks / HTTP / UDP
- **UDP** (`127.0.0.1:47831`): fire-and-forget JSON packet:
  ```json
  {"harness":"custom","session_id":"1","status":"running","subagent_count":2,"label":"BUILD","pulse":true}
  ```
- **HTTP** (`127.0.0.1:47832`):
  - `GET /v1/status`
  - `POST /v1/events`
  - `POST /v1/control` (`{"hud":"toggle","spectrum":"toggle","placement":"bottom","demo":"off","config":"toggle","width_pct":70,"height_pct":100,"glow_pct":100,"quit":false}`)

## Placement, Hover-to-Hide, Size & Glow Sliders & Persistence

- **4-Edge Placement**: Anchor Aurora to **Bottom**, **Top**, **Left**, or **Right** via the macOS menu bar (**Placement** submenu), the **`BOTTOM / TOP / LEFT / RIGHT`** pills inside **Configure Size & Glow...**, or `aurora placement <bottom|top|left|right>`.
- **Hardline Hover-to-Hide**: Moving your cursor onto the active aurora body (from its top ribbon hardlines inward to the screen edge) automatically fades Aurora out so underlying menus, docks, and tabs are never blocked; moving away or above the hardlines brings it right back.
- Open the **Status Spectrum** color legend anytime from the macOS menu bar tray (**Toggle Status Spectrum**), via the **[LEGEND]** button inside the configuration card, or via CLI (`aurora spectrum toggle`).
- Open the interactive slider panel from the macOS menu bar tray (**Configure Size & Glow...**) or via CLI (`aurora config`), then drag **Horizontal Width** (`15%–100%`), **Vertical Height** (`20%–200%`), and **Atmospheric Glow** (`0%–200%`) while watching the northern lights update live underneath.
- Preferences are automatically saved to `~/.config/aurora/config.json` (macOS/Linux) or `%APPDATA%\aurora\config.json` (Windows).

## macOS Gatekeeper & Release Signing

- **Quarantine-free by default:** Installing via `install.sh` (using `curl`) avoids browser quarantine flags, explicitly clears `com.apple.quarantine` if present, unlinks any older binary before replacing it (preventing Apple Silicon kernel vnode signature-cache `SIGKILL`), and verifies/applies an ad-hoc `codesign` signature.
- **Manual browser download fallback:** If you manually download a `.tar.gz` from GitHub Releases in Safari/Chrome, clear the quarantine attribute before running:
  ```bash
  xattr -dr com.apple.quarantine ./aurora
  ```
- **Optional Apple Developer ID Notarization in CI:** [release.yml](./.github/workflows/release.yml) automatically performs Developer ID signing and `xcrun notarytool` notarization if you add these repository secrets in GitHub:
  - `APPLE_CERTIFICATE` (base64-encoded `.p12`) & `APPLE_CERTIFICATE_PASSWORD`
  - `APPLE_SIGNING_IDENTITY` (e.g. `Developer ID Application: Your Name (TEAMID)`)
  - `APPLE_ID`, `APPLE_TEAM_ID`, and `APPLE_APP_SPECIFIC_PASSWORD`

## Cross-Platform Build

- **macOS** (Metal): `cargo build --release`
- **Windows** (DX12 / Vulkan): `cargo build --release`
- **Linux** (Vulkan / OpenGL on X11/Wayland):
  ```bash
  sudo apt-get install -y pkg-config libx11-dev libxcursor-dev libxrandr-dev libxi-dev libxkbcommon-dev libwayland-dev
  cargo build --release
  ```
- **All 5 release targets in parallel locally (macOS + Docker + `gh`):**
  ```bash
  ./scripts/release-local.sh
  ```

## License

MIT — see [LICENSE](./LICENSE).
