#!/usr/bin/env bash
# Verification for T23.1: unified crates/bim-shaders (WGSL -> GLSL ES 3.00 via naga),
# canonical instanced RenderScene (zero flat world-space buffers), fwidth AA triplanar PBR,
# horizon-clipped/faded Site solid skirt vs section-box cut soil cap, and --datetime solar positioning.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"

echo "==> T23.1 building bim CLI and running unit tests (bim-shaders, bim-render, bim-bench)"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-shaders -p bim-render -p bim-bench
cargo build --manifest-path "$ROOT/Cargo.toml" --bin bim
TMP_DIR="$(mktemp -d -t judge-t231-bin-XXXXXX)"
trap 'rm -rf "$TMP_DIR"' EXIT
cp "$CARGO_TARGET_DIR/debug/bim" "$TMP_DIR/bim"
BIM="$TMP_DIR/bim"

echo "==> T23.1 shader parity, canonical RenderScene, moire, horizon skirt & --datetime checks"
python3 -I -B "$ROOT/judges/T23.1/check.py" "$BIM" "$ROOT" "$CARGO_TARGET_DIR"

echo "T23.1 PASS"
