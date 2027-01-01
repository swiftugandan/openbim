#!/usr/bin/env bash
# Verification for T10.1: (1) bim-wasm Model material views (zero-copy triangleMaterial()/materials()) and
# setVisibility() masking, in Node against the wasm-pack builds; (2) `bim render` draws trade-package extension
# kinds (Model::compile_with_kinds), verified by PNG pixel difference; (3) T7.5 incremental_ms < 50 on 100k elements.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
cargo build -q --release -p bim-cli || fail "cargo build --release -p bim-cli failed"
bim="$CARGO_TARGET_DIR/release/bim"
[ -f packages/bim-wasm/build.sh ] || fail "packages/bim-wasm/build.sh missing"
rm -rf packages/bim-wasm/pkg-node packages/bim-wasm/pkg-web
bash packages/bim-wasm/build.sh >/dev/null || fail "packages/bim-wasm/build.sh failed"
for d in pkg-node pkg-web; do [ -d "packages/bim-wasm/$d" ] || fail "build.sh did not produce packages/bim-wasm/$d"; done
node judges/T10.1/check.mjs
"$py" -I -B judges/T10.1/render_bench.py "$bim"
echo "T10.1 judge: all checks passed"
