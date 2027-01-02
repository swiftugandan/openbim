#!/usr/bin/env bash
# Verification for T25.2: Mindlin–Reissner 2D slab plate FEM, slab–column punching shear,
# lateral shear-wall distribution, and StructEngine::metrics max_utilization.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

py="$ROOT/.oracles/py/bin/python"
[ -x "$py" ] || fail "missing oracle $py"

echo "[1/3] Running bim-struct unit tests (incl. MITC4, punching shear, shear walls & metrics)..."
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-struct -q || fail "bim-struct tests failed"
cargo test --manifest-path "$ROOT/Cargo.toml" -p bim-struct --no-default-features --lib -q \
  || fail "bim-struct --no-default-features tests failed"
echo "  [ok] bim-struct tests passed"

echo "[2/3] Building bim-cli and snapshotting binary..."
cargo build --manifest-path "$ROOT/Cargo.toml" -q -p bim-cli || fail "cargo build -p bim-cli failed"
tmp_bin="$(mktemp -d -t judge-t252-bin-XXXXXX)"
trap 'rm -rf "$tmp_bin"' EXIT
cp "$CARGO_TARGET_DIR/debug/bim" "$tmp_bin/bim"
chmod +x "$tmp_bin/bim"

echo "[3/3] Checking Timoshenko Navier series, punching shear, shear walls & Oakridge House v4..."
"$py" -I -B "$ROOT/judges/T25.2/check.py" "$tmp_bin/bim" "$ROOT/examples/oakridge-house" \
  || fail "T25.2 analytical oracle checks failed"

echo "T25.2 judge: all checks passed"
