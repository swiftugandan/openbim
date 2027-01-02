#!/usr/bin/env bash
# Verification for T16.2: pure wasm32-compatible bim-mep auto-synthesizing orthogonal router,
# velocity sizing, "electrical" service without density/viscosity, WNTR cross-check, and MEP
# code checks across ibc/eurocode/uk-regs.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo check -q --target wasm32-unknown-unknown -p bim-mep || fail "cargo check --target wasm32-unknown-unknown -p bim-mep failed"
cargo build -q -p bim-cli -p bim-mcp || fail "cargo build -p bim-cli -p bim-mcp failed"
bim="$CARGO_TARGET_DIR/debug/bim"
mcp="$CARGO_TARGET_DIR/debug/bim-mcp"
[ -x "$bim" ] || fail "binary bim not built"
[ -x "$mcp" ] || fail "binary bim-mcp not built"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
"$py" -I -B judges/T16.2/check.py "$bim" "$mcp" "$tmp"
echo "T16.2 judge: all checks passed"
