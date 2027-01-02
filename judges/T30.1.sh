#!/usr/bin/env bash
# Verification for T30.1: Golden House & Campus Gate.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/.build/judges}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

# Resolve .oracles in repo root or git common dir (for isolated worktrees).
COMMON_ROOT="$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir 2>/dev/null || echo "$ROOT/.git")")"
ORACLES="$ROOT/.oracles"
if [ ! -d "$ORACLES" ]; then
  ORACLES="$COMMON_ROOT/.oracles"
fi
PY="$ORACLES/py/bin/python"
[ -x "$PY" ] || fail "missing python oracle venv at $PY"
[ -d "$ORACLES/node/node_modules/playwright-core" ] || fail "missing playwright-core oracle"
[ -d "$ORACLES/node/node_modules/@axe-core/playwright" ] || fail "missing @axe-core/playwright oracle"
[ -d "$ORACLES/node/node_modules/gltf-validator" ] || fail "missing gltf-validator oracle"

TMP="$(mktemp -d -t judge-t301-XXXXXX)"
trap 'rm -rf "$TMP"' EXIT

echo "==> T30.1 building bim CLI (debug)"
cargo build --manifest-path "$ROOT/Cargo.toml" -p bim-cli --bin bim >/dev/null || fail "cargo build --bin bim failed"
cp "$CARGO_TARGET_DIR/debug/bim" "$TMP/bim"
chmod +x "$TMP/bim"
BIM="$TMP/bim"

echo "==> T30.1 running Python golden gate (schema, SDK, diagnostics, compliance, clashes, solvers, visual oracles, PDF, IFC, GLB, gbXML, BCF, wss:// merge)"
"$PY" -I -B "$ROOT/judges/T30.1/check.py" "$BIM" "$ROOT" "$ORACLES" "$TMP"

echo "==> T30.1 building bim-wasm / Studio dist (if needed)"
if [ ! -d "$ROOT/packages/bim-wasm/pkg-web" ] || [ ! -d "$ROOT/packages/bim-wasm/dist" ]; then
  bash "$ROOT/packages/bim-wasm/build.sh" >/dev/null || fail "bim-wasm build failed"
fi
if [ ! -d "$ROOT/apps/studio/dist" ]; then
  npm --prefix "$ROOT" run build --workspace apps/studio >/dev/null || fail "studio build failed"
fi
if grep -rn "SharedArrayBuffer" "$ROOT/apps/studio/dist/assets/"*.js >/dev/null 2>&1; then
  fail "apps/studio/dist must not reference SharedArrayBuffer"
fi

echo "==> T30.1 running live Studio Playwright + axe-core + WebGL2 visual oracle gate"
node "$ROOT/judges/T30.1/studio_gate.mjs" "$ROOT" "$ORACLES" "$BIM" "$TMP"

echo "==> T30.1 running hardware-aware 100k bim bench (release)"
cargo build --manifest-path "$ROOT/Cargo.toml" --release -p bim-cli --bin bim >/dev/null || fail "cargo build --release --bin bim failed"
cp "$CARGO_TARGET_DIR/release/bim" "$TMP/bim-release"
chmod +x "$TMP/bim-release"
BIM_REL="$TMP/bim-release"

probe_line=$("$BIM_REL" bench --elements 10 2>/dev/null || true)
adapter=$(sed -n 's/.*adapter="\([^"]*\)".*/\1/p' <<<"$probe_line" | head -n1)
echo "    adapter: ${adapter:-unknown}"

bench_rc=0
bench_json=$("$BIM_REL" bench --elements 100000 --json) || bench_rc=$?
echo "    $bench_json"
python3 -I - "$bench_json" "$bench_rc" "${adapter:-}" <<'PY'
import json, math, sys
raw, rc, adapter = sys.argv[1], int(sys.argv[2]), sys.argv[3]
out = json.loads(raw)
for k in ("elements", "triangles", "build_ms", "incremental_ms", "frame_ms_p50", "frame_ms_p95", "raycast_us"):
    v = out.get(k)
    if not isinstance(v, (int, float)) or isinstance(v, bool) or not math.isfinite(v) or v <= 0:
        sys.exit(f"JUDGE FAIL: invalid {k}: {v!r}")
if out["elements"] < 100_000:
    sys.exit(f"JUDGE FAIL: elements={out['elements']} < 100000")
if out["triangles"] < 2_000_000:
    sys.exit(f"JUDGE FAIL: triangles={out['triangles']} < 2000000")
low_adapter = adapter.lower()
is_sw = any(s in low_adapter for s in ("llvmpipe", "lavapipe", "swiftshader"))
expected_rc = 1 if (out["incremental_ms"] >= 50.0 or out["frame_ms_p95"] >= 16.6) else 0
if rc != expected_rc:
    sys.exit(f"JUDGE FAIL: bim bench exited {rc} (expected {expected_rc} for {out})")
if is_sw:
    if out["incremental_ms"] >= 300.0:
        sys.exit(f"JUDGE FAIL: incremental_ms={out['incremental_ms']:.2f} >= 300.0 catastrophic regression guard on {adapter}")
    print(f"    note: container VM / software rasterizer ({adapter}); incremental_ms={out['incremental_ms']:.2f} ms (< 300.0 guard)")
else:
    if out["incremental_ms"] >= 50.0:
        sys.exit(f"JUDGE FAIL: incremental_ms={out['incremental_ms']:.2f} >= 50.0")
    if out["frame_ms_p95"] >= 16.6:
        sys.exit(f"JUDGE FAIL: frame_ms_p95={out['frame_ms_p95']:.2f} >= 16.6 on {adapter}")
PY

echo "T30.1 PASS"
