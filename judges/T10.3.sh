#!/usr/bin/env bash
# Verification for T10.3: WebGPU/WebGL2 PBR parity & binary .glb / PBR .gltf hierarchy exporter
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py"
[ -d .oracles/node/node_modules/playwright-core ] || fail "playwright-core oracle missing"
[ -d .oracles/node/node_modules/gltf-validator ] || fail "gltf-validator oracle missing"
cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"

[ -f packages/bim-wasm/build.sh ] || fail "build.sh missing"
bash packages/bim-wasm/build.sh >/dev/null || fail "bim-wasm build failed"
npm run build --silent --workspace packages/web-viewport >/dev/null || fail "web-viewport build failed"

"$py" -I -B judges/T10.3/check_gltf.py "$bim"
exec node judges/T10.3/run.mjs
