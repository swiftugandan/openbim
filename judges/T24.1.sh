#!/usr/bin/env bash
# Verification for T24.1: Unified 1-to-N two-pass bim sheet scale resolution,
# ISO 129-1 90° CCW vertical dims, deduplicated elevation chains, smart small-room tags,
# sheet-level collision solver, automatic table pagination, Site.display_units (mm/m/ft-in),
# enlarged detail:<view>@x,y,w,h crops & DetailMarker bubbles, and DXF BLOCK/INSERT + Paper Space LAYOUTs.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
PY="$ROOT/.oracles/py/bin/python"
[ -x "$PY" ] || PY="python3"

echo "==> T24.1 running unit tests (bim-model drawing, bim-draw, bim-cli sheet/geometry)"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-model --lib drawing::
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-draw
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-cli --lib sheet::
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-cli --lib geometry::

echo "==> T24.1 building bim CLI"
cargo build --manifest-path "$ROOT/Cargo.toml" --bin bim
TMP_DIR="$(mktemp -d -t judge-t241-bin-XXXXXX)"
trap 'rm -rf "$TMP_DIR"' EXIT
cp "$CARGO_TARGET_DIR/debug/bim" "$TMP_DIR/bim"
BIM="$TMP_DIR/bim"

echo "==> T24.1 running Python SVG/PDF/DXF/ezdxf oracle checks"
"$PY" -I -B "$ROOT/judges/T24.1/check.py" "$BIM" "$ROOT"

echo "T24.1 PASS"
