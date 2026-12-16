#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist"

TAG=""
SKIP_PUBLISH=0
PUBLISH_ONLY=0
DRAFT=0
AUTO_SETUP=1

usage() {
  cat <<'EOF'
Build all 5 Aurora release targets in parallel locally and publish via gh release.

Usage:
  ./scripts/release-local.sh [vX.Y.Z] [options]

Options:
  --tag <vX.Y.Z>           Release tag (defaults to v<version> from Cargo.toml)
  --skip-publish           Build and package into dist/ without running gh release
  --build-only             Alias for --skip-publish
  --publish-only           Skip builds and publish existing dist/ artifacts via gh release
  --draft                  Create the GitHub release as a draft
  --no-auto-setup          Do not bootstrap rustup automatically if missing
  -h, --help               Show this help
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --tag)
      shift
      [ $# -gt 0 ] || { echo "Missing value for --tag" >&2; exit 2; }
      TAG="$1"
      ;;
    --skip-publish|--build-only)
      SKIP_PUBLISH=1
      ;;
    --publish-only)
      PUBLISH_ONLY=1
      ;;
    --draft)
      DRAFT=1
      ;;
    --no-auto-setup)
      AUTO_SETUP=0
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    -*)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
    *)
      if [ -z "$TAG" ]; then
        TAG="$1"
      else
        echo "Unexpected positional argument: $1" >&2
        usage >&2
        exit 2
      fi
      ;;
  esac
  shift
done

if [ -z "$TAG" ]; then
  PKG_VER="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT_DIR/Cargo.toml" | head -n 1)"
  [ -n "$PKG_VER" ] || { echo "Could not determine version from Cargo.toml" >&2; exit 1; }
  TAG="v$PKG_VER"
fi

case "$TAG" in
  v*) ;;
  *) TAG="v$TAG" ;;
esac

EXPECTED_FILES=(
  "aurora-aarch64-apple-darwin.tar.gz"
  "aurora-aarch64-apple-darwin.tar.gz.sha256"
  "aurora-x86_64-apple-darwin.tar.gz"
  "aurora-x86_64-apple-darwin.tar.gz.sha256"
  "aurora-aarch64-unknown-linux-gnu.tar.gz"
  "aurora-aarch64-unknown-linux-gnu.tar.gz.sha256"
  "aurora-x86_64-unknown-linux-gnu.tar.gz"
  "aurora-x86_64-unknown-linux-gnu.tar.gz.sha256"
  "aurora-x86_64-pc-windows-msvc.zip"
  "aurora-x86_64-pc-windows-msvc.zip.sha256"
  "SHA256SUMS.txt"
  "install.sh"
  "install.ps1"
)

verify_dist_files() {
  local missing=0
  for f in "${EXPECTED_FILES[@]}"; do
    if [ ! -f "$DIST_DIR/$f" ]; then
      echo "Missing expected artifact in dist/: $f" >&2
      missing=1
    fi
  done
  [ "$missing" -eq 0 ] || exit 1
}

find_rustup() {
  if command -v rustup >/dev/null 2>&1; then
    command -v rustup
    return 0
  fi
  for candidate in \
    "$HOME/.cargo/bin/rustup" \
    "/opt/homebrew/opt/rustup/bin/rustup" \
    "/usr/local/opt/rustup/bin/rustup"; do
    if [ -x "$candidate" ]; then
      echo "$candidate"
      return 0
    fi
  done
  return 1
}

sign_macos_binary() {
  local bin="$1"
  xattr -cr "$bin"

  if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
    codesign --force --options runtime --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$bin"
    codesign --verify --verbose "$bin"

    if [ -n "${APPLE_KEYCHAIN_PROFILE:-}" ]; then
      local notary_zip="$bin.notary.zip"
      ditto -c -k --keepParent "$bin" "$notary_zip"
      xcrun notarytool submit "$notary_zip" --keychain-profile "$APPLE_KEYCHAIN_PROFILE" --wait
      rm -f "$notary_zip"
    elif [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] && [ -n "${APPLE_APP_SPECIFIC_PASSWORD:-}" ]; then
      local notary_zip="$bin.notary.zip"
      ditto -c -k --keepParent "$bin" "$notary_zip"
      xcrun notarytool submit "$notary_zip" \
        --apple-id "$APPLE_ID" \
        --team-id "$APPLE_TEAM_ID" \
        --password "$APPLE_APP_SPECIFIC_PASSWORD" \
        --wait
      rm -f "$notary_zip"
    fi
  else
    codesign --force --deep --sign - "$bin"
    codesign --verify --verbose "$bin"
  fi
}

build_macos_target() {
  local target="$1"
  local target_dir="$ROOT_DIR/target/release-builds/$target"
  local stage="$WORK_TMP/stage-$target"
  local archive="aurora-${target}.tar.gz"

  echo "[${target}] Compiling..."
  CARGO_TARGET_DIR="$target_dir" "$RUSTUP_BIN" run stable \
    cargo build --manifest-path "$ROOT_DIR/Cargo.toml" --release --locked --target "$target"

  local bin="$target_dir/$target/release/aurora"
  sign_macos_binary "$bin"

  rm -rf "$stage"
  mkdir -p "$stage"
  cp "$bin" "$stage/aurora"
  cp "$ROOT_DIR/README.md" "$ROOT_DIR/LICENSE" "$stage/"
  chmod 755 "$stage/aurora"

  COPYFILE_DISABLE=1 tar -C "$stage" -czf "$DIST_DIR/$archive" aurora README.md LICENSE
  (cd "$DIST_DIR" && shasum -a 256 "$archive" > "${archive}.sha256")
  echo "[${target}] Packaged $archive"
}

build_linux_target() {
  local target="$1"
  local platform="$2"
  local image="$3"
  local vol_target="$4"
  local archive="aurora-${target}.tar.gz"

  echo "[${target}] Compiling in Docker ($platform)..."
  docker run --rm --platform "$platform" \
    -v "$ROOT_DIR:/src:ro" \
    -v "$DIST_DIR:/dist" \
    -v "aurora-cargo-registry:/usr/local/cargo/registry" \
    -v "aurora-cargo-git:/usr/local/cargo/git" \
    -v "${vol_target}:/target" \
    -e CARGO_TARGET_DIR=/target \
    "$image" \
    bash -lc "
      set -euo pipefail
      cargo build --manifest-path /src/Cargo.toml --release --locked --target '$target'
      STAGE=\$(mktemp -d)
      trap 'rm -rf \"\$STAGE\"' EXIT
      cp '/target/${target}/release/aurora' \"\$STAGE/aurora\"
      cp /src/README.md /src/LICENSE \"\$STAGE/\"
      chmod 755 \"\$STAGE/aurora\"
      tar -C \"\$STAGE\" -czf '/dist/${archive}' aurora README.md LICENSE
      (cd /dist && sha256sum '${archive}' > '${archive}.sha256')
    "
  echo "[${target}] Packaged $archive"
}

build_windows_target() {
  local target="x86_64-pc-windows-msvc"
  local archive="aurora-${target}.zip"

  echo "[${target}] Cross-compiling in Docker (linux/arm64 + cargo-xwin)..."
  docker run --rm --platform linux/arm64 \
    -v "$ROOT_DIR:/src:ro" \
    -v "$DIST_DIR:/dist" \
    -v "aurora-cargo-registry:/usr/local/cargo/registry" \
    -v "aurora-cargo-git:/usr/local/cargo/git" \
    -v "aurora-xwin-cache:/root/.cache/cargo-xwin" \
    -v "aurora-target-x86_64-windows:/target" \
    -e CARGO_TARGET_DIR=/target \
    aurora-builder:linux-arm64 \
    bash -lc "
      set -euo pipefail
      cargo xwin build --xwin-arch x86_64 --manifest-path /src/Cargo.toml --release --locked --target '$target'
      STAGE=\$(mktemp -d)
      trap 'rm -rf \"\$STAGE\"' EXIT
      cp '/target/${target}/release/aurora.exe' \"\$STAGE/aurora.exe\"
      cp /src/README.md /src/LICENSE \"\$STAGE/\"
      (cd \"\$STAGE\" && zip -q '/dist/${archive}' aurora.exe README.md LICENSE)
      (cd /dist && sha256sum '${archive}' > '${archive}.sha256')
    "
  echo "[${target}] Packaged $archive"
}

if [ "$PUBLISH_ONLY" -eq 0 ]; then
  if [ "$(uname -s)" != "Darwin" ]; then
    echo "scripts/release-local.sh must run on macOS to build Darwin targets natively." >&2
    exit 1
  fi

  command -v docker >/dev/null 2>&1 || { echo "docker is required" >&2; exit 1; }
  docker info >/dev/null 2>&1 || { echo "Docker daemon is not running. Start Docker Desktop and retry." >&2; exit 1; }

  RUSTUP_BIN="$(find_rustup || true)"
  if [ -z "$RUSTUP_BIN" ]; then
    if [ "$AUTO_SETUP" -eq 0 ]; then
      echo "rustup not found and --no-auto-setup was passed." >&2
      exit 1
    fi
    echo "Installing rustup (minimal stable + macOS arm64/x86_64 targets)..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | sh -s -- -y --no-modify-path --default-toolchain stable --profile minimal \
          --target aarch64-apple-darwin,x86_64-apple-darwin
    RUSTUP_BIN="$HOME/.cargo/bin/rustup"
  fi

  echo "Ensuring macOS Rust targets (aarch64-apple-darwin, x86_64-apple-darwin)..."
  "$RUSTUP_BIN" toolchain install stable --profile minimal >/dev/null 2>&1 || true
  "$RUSTUP_BIN" target add --toolchain stable aarch64-apple-darwin x86_64-apple-darwin

  WORK_TMP="$(mktemp -d)"
  trap 'rm -rf "$WORK_TMP"' EXIT

  rm -rf "$DIST_DIR"
  mkdir -p "$DIST_DIR"

  echo "Pre-fetching Cargo dependencies on host and building Docker builder images..."
  "$RUSTUP_BIN" run stable cargo fetch --manifest-path "$ROOT_DIR/Cargo.toml" --locked &
  FETCH_HOST_PID=$!

  docker build --platform linux/arm64 --build-arg WITH_XWIN=1 \
    -t aurora-builder:linux-arm64 \
    -f "$ROOT_DIR/scripts/Dockerfile.release-builder" \
    "$ROOT_DIR/scripts" > "$WORK_TMP/docker-build-arm64.log" 2>&1 &
  DOCKER_ARM64_PID=$!

  docker build --platform linux/amd64 --build-arg WITH_XWIN=0 \
    -t aurora-builder:linux-amd64 \
    -f "$ROOT_DIR/scripts/Dockerfile.release-builder" \
    "$ROOT_DIR/scripts" > "$WORK_TMP/docker-build-amd64.log" 2>&1 &
  DOCKER_AMD64_PID=$!

  if ! wait "$FETCH_HOST_PID"; then
    echo "Host cargo fetch failed" >&2
    exit 1
  fi
  if ! wait "$DOCKER_ARM64_PID"; then
    cat "$WORK_TMP/docker-build-arm64.log" >&2
    exit 1
  fi
  if ! wait "$DOCKER_AMD64_PID"; then
    cat "$WORK_TMP/docker-build-amd64.log" >&2
    exit 1
  fi

  echo "Pre-warming shared Docker Cargo registry cache..."
  docker run --rm --platform linux/arm64 \
    -v "$ROOT_DIR:/src:ro" \
    -v "aurora-cargo-registry:/usr/local/cargo/registry" \
    -v "aurora-cargo-git:/usr/local/cargo/git" \
    aurora-builder:linux-arm64 \
    cargo fetch --manifest-path /src/Cargo.toml --locked

  echo "Launching all 5 release builds in parallel..."
  TARGETS=(
    "aarch64-apple-darwin"
    "x86_64-apple-darwin"
    "aarch64-unknown-linux-gnu"
    "x86_64-unknown-linux-gnu"
    "x86_64-pc-windows-msvc"
  )

  build_macos_target "aarch64-apple-darwin" > "$WORK_TMP/aarch64-apple-darwin.log" 2>&1 &
  P1=$!
  build_macos_target "x86_64-apple-darwin" > "$WORK_TMP/x86_64-apple-darwin.log" 2>&1 &
  P2=$!
  build_linux_target "aarch64-unknown-linux-gnu" "linux/arm64" "aurora-builder:linux-arm64" "aurora-target-aarch64-linux" > "$WORK_TMP/aarch64-unknown-linux-gnu.log" 2>&1 &
  P3=$!
  build_linux_target "x86_64-unknown-linux-gnu" "linux/amd64" "aurora-builder:linux-amd64" "aurora-target-x86_64-linux" > "$WORK_TMP/x86_64-unknown-linux-gnu.log" 2>&1 &
  P4=$!
  build_windows_target > "$WORK_TMP/x86_64-pc-windows-msvc.log" 2>&1 &
  P5=$!

  PIDS=("$P1" "$P2" "$P3" "$P4" "$P5")
  FAILED=0
  for idx in "${!TARGETS[@]}"; do
    t="${TARGETS[$idx]}"
    pid="${PIDS[$idx]}"
    if wait "$pid"; then
      echo "  [OK] $t"
    else
      echo "  [FAIL] $t — log follows:" >&2
      cat "$WORK_TMP/${t}.log" >&2
      FAILED=1
    fi
  done
  [ "$FAILED" -eq 0 ] || exit 1

  cp "$ROOT_DIR/install.sh" "$ROOT_DIR/install.ps1" "$DIST_DIR/"
  chmod 755 "$DIST_DIR/install.sh"
  (
    cd "$DIST_DIR"
    LC_ALL=C ls -1 *.sha256 | sort | xargs cat > SHA256SUMS.txt
  )
fi

verify_dist_files

echo ""
echo "=== dist/ contents for $TAG ==="
ls -lh "$DIST_DIR"
echo ""
echo "=== SHA256SUMS.txt ==="
cat "$DIST_DIR/SHA256SUMS.txt"

if [ "$SKIP_PUBLISH" -eq 1 ]; then
  echo ""
  echo "Skipping publish (--skip-publish). Run to publish:"
  echo "  ./scripts/release-local.sh --publish-only $TAG"
  exit 0
fi

command -v gh >/dev/null 2>&1 || { echo "gh CLI is required to publish" >&2; exit 1; }
if ! gh auth status >/dev/null 2>&1; then
  echo "" >&2
  echo "All release artifacts are ready in $DIST_DIR, but gh is not authenticated." >&2
  echo "Refresh authentication and publish without rebuilding:" >&2
  echo "  gh auth refresh -h github.com" >&2
  echo "  ./scripts/release-local.sh --publish-only $TAG" >&2
  exit 1
fi

cd "$ROOT_DIR"
ASSETS=()
for f in "${EXPECTED_FILES[@]}"; do
  ASSETS+=("$DIST_DIR/$f")
done

if gh release view "$TAG" >/dev/null 2>&1; then
  echo "Updating existing GitHub release $TAG..."
  gh release upload "$TAG" "${ASSETS[@]}" --clobber
else
  echo "Creating GitHub release $TAG..."
  CREATE_ARGS=("$TAG" "${ASSETS[@]}" --title "Aurora $TAG" --generate-notes)
  if [ "$DRAFT" -eq 1 ]; then
    CREATE_ARGS+=(--draft)
  fi
  gh release create "${CREATE_ARGS[@]}"
fi

echo "Published GitHub release $TAG."
