#!/usr/bin/env bash
# Verification for T23.2: bim-wasm canonical instanced family views, web-viewport bim-shaders
# consumer (WGSL + naga GLSL ES 3.00), mountThree InstancedMesh, spatial-chunk LOD streaming,
# interactive 3D gizmos, and judges/visual_oracles.py.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"

echo "==> T23.2 verifying shaders.generated.js matches crates/bim-shaders byte-for-byte"
TMP_SHADERS="$(mktemp -t judge-t232-shaders-XXXXXX.js)"
trap 'rm -f "$TMP_SHADERS"' EXIT
cargo run --manifest-path "$ROOT/Cargo.toml" -p bim-shaders --bin export-shaders > "$TMP_SHADERS"
diff -u "$ROOT/packages/web-viewport/src/viewport/shaders.generated.js" "$TMP_SHADERS"

echo "==> T23.2 building packages/bim-wasm (pkg-node + pkg-web)"
bash "$ROOT/packages/bim-wasm/build.sh"

echo "==> T23.2 typechecking and building web-viewport + apps/studio"
npm --prefix "$ROOT" run typecheck --workspaces
npm --prefix "$ROOT" run build --workspace packages/web-viewport
npm --prefix "$ROOT" run build --workspace apps/studio

echo "==> T23.2 running bim-wasm zero-copy, shader parity, 100k LOD, mountThree & Playwright WebGL2 gizmo checks"
node "$ROOT/judges/T23.2/check.mjs" "$ROOT"

echo "==> T23.2 running visual_oracles.py --self-test"
"$ROOT/.oracles/py/bin/python" -I -B "$ROOT/judges/visual_oracles.py" --self-test

echo "T23.2 PASS"
