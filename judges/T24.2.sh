#!/usr/bin/env bash
# Verification for T24.2: Multi-page PDF 1.7 output in bim sheet / bim export with
# compact built-in technical TTF, on-demand font injection (CJK + Arabic/RTL via
# rustybuzz + unicode-bidi + subsetter), outline bookmarks, internal clickable /Link
# annotations, and vector-clipped detail: viewports.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
PY="$ROOT/.oracles/py/bin/python"
[ -x "$PY" ] || PY="python3"

echo "==> T24.2 running unit tests (bim-draw, bim-cli sheet/geometry)"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-draw
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-cli --lib sheet::
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-cli --lib geometry::

echo "==> T24.2 building bim CLI"
cargo build --manifest-path "$ROOT/Cargo.toml" --bin bim
TMP_DIR="$(mktemp -d -t judge-t242-bin-XXXXXX)"
trap 'rm -rf "$TMP_DIR"' EXIT
cp "$CARGO_TARGET_DIR/debug/bim" "$TMP_DIR/bim"
BIM="$TMP_DIR/bim"

echo "==> T24.2 running Python pypdf Unicode/font/bookmark/link/clip oracle checks"
"$PY" -I -B "$ROOT/judges/T24.2/check.py" "$BIM" "$ROOT"

echo "T24.2 PASS"
