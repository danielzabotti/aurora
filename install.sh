#!/bin/sh
set -eu

AURORA_REPO="${AURORA_REPO:-danielzabotti/aurora}"
AURORA_VERSION="${AURORA_VERSION:-latest}"
INSTALL_DIR="${AURORA_INSTALL_DIR:-$HOME/.local/bin}"
HOOK_MODE="none"
RUN_SERVICE=0
RUN_START=0
FROM_SOURCE=0

usage() {
  cat <<'EOF'
Aurora installer (macOS & Linux)

Usage:
  install.sh [options]

Options:
  --version <tag|latest>  Release tag to install (e.g. v0.1.0, default: latest)
  --dir <path>            Install directory (default: $HOME/.local/bin)
  --hooks                 Install hooks for detected harnesses (Antigravity, Claude, Gemini)
  --all-hooks             Install hooks for all supported harnesses
  --service               Install & start login auto-start service (LaunchAgent / systemd)
  --start                 Launch Aurora overlay in the background after install
  --from-source           Build from GitHub source with cargo instead of downloading binary
  -h, --help              Show this help
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --version)
      shift
      [ $# -gt 0 ] || { echo "Missing value for --version" >&2; exit 2; }
      AURORA_VERSION="$1"
      ;;
    --dir)
      shift
      [ $# -gt 0 ] || { echo "Missing value for --dir" >&2; exit 2; }
      INSTALL_DIR="$1"
      ;;
    --hooks)
      HOOK_MODE="detected"
      ;;
    --all-hooks)
      HOOK_MODE="all"
      ;;
    --service)
      RUN_SERVICE=1
      ;;
    --start)
      RUN_START=1
      ;;
    --from-source)
      FROM_SOURCE=1
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Darwin)
    case "$ARCH" in
      arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
      x86_64|amd64)  TARGET="x86_64-apple-darwin" ;;
      *) echo "Unsupported macOS architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  Linux)
    case "$ARCH" in
      x86_64|amd64)  TARGET="x86_64-unknown-linux-gnu" ;;
      arm64|aarch64) TARGET="aarch64-unknown-linux-gnu" ;;
      *) echo "Unsupported Linux architecture: $ARCH" >&2; exit 1 ;;
    esac
    ;;
  *)
    echo "Unsupported OS: $OS (use install.ps1 on Windows)" >&2
    exit 1
    ;;
esac

TMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

sha256_file() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  elif command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    echo ""
  fi
}

prepare_macos_binary() {
  bin_path="$1"
  if [ "$OS" = "Darwin" ]; then
    xattr -dr com.apple.quarantine "$bin_path" 2>/dev/null || true
    if command -v codesign >/dev/null 2>&1; then
      if ! codesign -v "$bin_path" >/dev/null 2>&1; then
        codesign --force --sign - "$bin_path" >/dev/null 2>&1 || true
      fi
    fi
  fi
}

install_from_source() {
  command -v cargo >/dev/null 2>&1 || {
    echo "cargo is required to build Aurora from source. Install Rust from https://rustup.rs" >&2
    exit 1
  }
  echo "Building Aurora from https://github.com/${AURORA_REPO}.git ..."
  CARGO_ROOT="$TMP_DIR/cargo-root"
  if [ "$AURORA_VERSION" != "latest" ]; then
    cargo install --git "https://github.com/${AURORA_REPO}.git" --tag "$AURORA_VERSION" --locked --root "$CARGO_ROOT"
  else
    cargo install --git "https://github.com/${AURORA_REPO}.git" --locked --root "$CARGO_ROOT"
  fi
  cp "$CARGO_ROOT/bin/aurora" "$TMP_DIR/aurora"
}

ARCHIVE="aurora-${TARGET}.tar.gz"
if [ "$AURORA_VERSION" = "latest" ]; then
  BASE_URL="https://github.com/${AURORA_REPO}/releases/latest/download"
else
  case "$AURORA_VERSION" in
    v*) TAG="$AURORA_VERSION" ;;
    *)  TAG="v$AURORA_VERSION" ;;
  esac
  BASE_URL="https://github.com/${AURORA_REPO}/releases/download/${TAG}"
fi

INSTALLED_FROM_RELEASE=0
if [ "$FROM_SOURCE" -eq 0 ]; then
  command -v curl >/dev/null 2>&1 || { echo "curl is required" >&2; exit 1; }
  echo "Downloading ${ARCHIVE} from ${BASE_URL}..."
  if curl -fsSL "${BASE_URL}/${ARCHIVE}" -o "$TMP_DIR/${ARCHIVE}"; then
    if curl -fsSL "${BASE_URL}/${ARCHIVE}.sha256" -o "$TMP_DIR/${ARCHIVE}.sha256"; then
      EXPECTED="$(awk '{print $1}' "$TMP_DIR/${ARCHIVE}.sha256")"
      ACTUAL="$(sha256_file "$TMP_DIR/${ARCHIVE}")"
      if [ -n "$ACTUAL" ] && [ -n "$EXPECTED" ] && [ "$ACTUAL" != "$EXPECTED" ]; then
        echo "Checksum verification failed for ${ARCHIVE} (expected $EXPECTED, got $ACTUAL)" >&2
        exit 1
      fi
    fi
    tar -xzf "$TMP_DIR/${ARCHIVE}" -C "$TMP_DIR"
    if [ ! -f "$TMP_DIR/aurora" ]; then
      echo "Archive did not contain aurora binary" >&2
      exit 1
    fi
    INSTALLED_FROM_RELEASE=1
  else
    echo "Prebuilt release asset not available at ${BASE_URL}/${ARCHIVE}." >&2
    if command -v cargo >/dev/null 2>&1; then
      echo "Falling back to building from source with cargo..." >&2
      install_from_source
    else
      echo "Failed to download ${ARCHIVE} and cargo is not installed for source fallback." >&2
      exit 1
    fi
  fi
else
  install_from_source
fi

mkdir -p "$INSTALL_DIR"
DEST="$INSTALL_DIR/aurora"
chmod 755 "$TMP_DIR/aurora"
prepare_macos_binary "$TMP_DIR/aurora"

# Unlink existing binary first so macOS arm64 never reuses a stale kernel vnode signature cache.
rm -f "$DEST"
mv "$TMP_DIR/aurora" "$DEST"
chmod 755 "$DEST"

if [ "$OS" = "Darwin" ]; then
  xattr -dr com.apple.quarantine "$DEST" 2>/dev/null || true
fi

VERSION_OUT="$("$DEST" --version 2>/dev/null || echo "installed")"
if [ "$INSTALLED_FROM_RELEASE" -eq 1 ]; then
  echo "Installed $VERSION_OUT ($TARGET) to $DEST"
else
  echo "Installed $VERSION_OUT (from source) to $DEST"
fi

case "$HOOK_MODE" in
  detected) "$DEST" install all --detected ;;
  all)      "$DEST" install all ;;
  *)        ;;
esac

if [ "$RUN_SERVICE" -eq 1 ]; then
  "$DEST" service install
elif [ "$RUN_START" -eq 1 ]; then
  if ! "$DEST" status >/dev/null 2>&1; then
    nohup "$DEST" >/dev/null 2>&1 &
    echo "Started Aurora overlay in the background."
  else
    echo "Aurora overlay is already running."
  fi
fi

case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    echo ""
    echo "Add $INSTALL_DIR to your PATH if not already configured:"
    echo "  export PATH=\"$INSTALL_DIR:\$PATH\""
    ;;
esac
