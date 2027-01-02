#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

# Ensure bim CLI binary exists.
cargo build --manifest-path "$ROOT/Cargo.toml" -p bim-cli --bin bim

# Build sample wasm32-wasip2 plugins (geometry-provider + generator on openbim:trade@1.0.0).
PLUGIN_TARGET="$CARGO_TARGET_DIR/t28-1-plugins"
cargo build --manifest-path "$ROOT/judges/T28.1/plugins/Cargo.toml" \
  --target wasm32-wasip2 --release --target-dir "$PLUGIN_TARGET"

# Build helper binary exercising bim-plugin signing, WasmGenerator validation, and Rust bim-sdk.
HELPER_TARGET="$CARGO_TARGET_DIR/t28-1-helper"
cargo build --manifest-path "$ROOT/judges/T28.1/helper/Cargo.toml" \
  --target-dir "$HELPER_TARGET"

# Snapshot bim binary so concurrent builds on shared target/ cannot clobber it mid-run.
SNAP_DIR="$(mktemp -d)"
trap 'rm -rf "$SNAP_DIR"' EXIT
cp "$CARGO_TARGET_DIR/debug/bim" "$SNAP_DIR/bim"
chmod +x "$SNAP_DIR/bim"

python3 "$ROOT/judges/T28.1/check.py" \
  "$ROOT" \
  "$SNAP_DIR/bim" \
  "$PLUGIN_TARGET/wasm32-wasip2/release/judge_t28_1_beacon.wasm" \
  "$PLUGIN_TARGET/wasm32-wasip2/release/judge_t28_1_gen.wasm" \
  "$HELPER_TARGET/debug/judge-t28-1-helper"
