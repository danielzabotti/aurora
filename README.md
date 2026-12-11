# Aurora

Cross-platform, ultra-lightweight northern-lights status overlay glued to the bottom edge of your screen, showing real-time agent harness status across **Antigravity**, **Antigravity IDE**, **Antigravity CLI**, **Claude Code**, **Gemini CLI**, and custom agents.

Built in **Pure Rust + `wgpu` (WGSL shaders) + `winit`** — compiling into a single stripped native binary (~4–6 MB) with zero WebView overhead.

## Status Spectrum

| Visual State | Palette | Meaning |
| --- | --- | --- |
| **Healthy / Idle** | Emerald (`#00F5A0` → `#059669`) | Session connected; gently dims to a 2px bottom-bezel shimmer after 20s of inactivity |
| **Processing / Active** | Mint-Cyan → Cobalt (`#00F5D4` → `#00BBF9`) | Single agent thinking or executing tools |
| **Multi-Agent Synthesis** | Indigo → Violet → Magenta (`#4F46E5` → `#EC4899`) + light pillars | 2+ concurrent agents or active subagents / swarms |
| **Intervention Required** | Coral-Orange → Amber-Gold (`#F97316` → `#FACC15`) | Agent awaiting user input/permission or stopped on error |

## Quick Start

```bash
cargo build --release
./target/release/aurora
```

### Useful CLI Commands

```bash
# Run with the optional Frame-1 bottom telemetry HUD bar visible
./target/release/aurora --hud

# Preview all 4 northern-lights states + dimmed idle mode
./target/release/aurora --demo

# Live control & inspection
./target/release/aurora hud toggle
./target/release/aurora demo toggle
./target/release/aurora status
./target/release/aurora quit

# Emit custom events from any script or harness
./target/release/aurora emit active --harness my-agent --label "RUNNING_TESTS"
./target/release/aurora emit synthesis --harness swarm --agents 4 --label "SWARM"
./target/release/aurora emit intervention --harness my-agent --label "CONFIRM"
./target/release/aurora emit idle --harness my-agent
```

## Connecting Agent Harnesses

### Antigravity / Antigravity IDE / Antigravity CLI
1. **Zero-config passive watching** works automatically on startup across `~/.gemini/antigravity/brain`, `~/.gemini/antigravity-ide/brain`, and `~/.gemini/antigravity-cli/brain`.
2. **Optional zero-latency lifecycle hooks** (`~/.gemini/config/hooks.json`):
   ```bash
   ./target/release/aurora install antigravity
   # or inspect before installing:
   ./target/release/aurora install antigravity --print
   # to remove:
   ./target/release/aurora uninstall antigravity
   ```

### Claude Code
- Passive watcher tails `~/.claude/projects/**/*.jsonl` automatically.
- Optional hooks (`~/.claude/settings.json`):
  ```bash
  ./target/release/aurora install claude --print
  ./target/release/aurora install claude
  ```

### Gemini CLI
- Install hooks (`~/.gemini/settings.json`):
  ```bash
  ./target/release/aurora install gemini --print
  ./target/release/aurora install gemini
  ```

### Custom Webhooks / HTTP / UDP
- **UDP** (`127.0.0.1:47831`): fire-and-forget JSON packet:
  ```json
  {"harness":"custom","session_id":"1","status":"running","subagent_count":2,"label":"BUILD","pulse":true}
  ```
- **HTTP** (`127.0.0.1:47832`):
  - `GET /v1/status`
  - `POST /v1/events`
  - `POST /v1/control` (`{"hud":"toggle","demo":"off","quit":false}`)

## Cross-Platform Build

- **macOS** (Metal): `cargo build --release`
- **Windows** (DX12 / Vulkan): `cargo build --release`
- **Linux** (Vulkan / OpenGL on X11/Wayland): `cargo build --release`
