#!/usr/bin/env bash
# Verification for T20.1: Golden visual, engineering, interop, sheet, and live Studio v3 gate
# on examples/oakridge-house/ (schema v3).
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.build/judges}"
export CHROME_BIN="${CHROME_BIN:-/usr/bin/google-chrome-stable}"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }

py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
[ -d .oracles/node/node_modules/playwright-core ] || fail "playwright-core oracle missing"
[ -d .oracles/node/node_modules/@axe-core/playwright ] || fail "@axe-core/playwright oracle missing"
[ -d .oracles/node/node_modules/gltf-validator ] || fail "gltf-validator oracle missing"
[ -d examples/oakridge-house ] || fail "examples/oakridge-house missing"
[ -d packages/bim-wasm/pkg-web ] || fail "packages/bim-wasm/pkg-web missing (run packages/bim-wasm/build.sh)"
[ -d packages/web-viewport/dist ] || fail "packages/web-viewport/dist missing (run npm run build -w packages/web-viewport)"
[ -d apps/studio/dist ] || fail "apps/studio/dist missing (run npm run build -w apps/studio)"

cargo build --release -q -p bim-cli || fail "cargo build --release -p bim-cli failed"
bim="$CARGO_TARGET_DIR/release/bim"
tmp=$(mktemp -d -t judge-t201-XXXXXX)
trap 'rm -rf "$tmp"' EXIT

house="examples/oakridge-house"

# 1. Validate against all 4 shipped code packs (0 violations, 0 dangling, 0 conflicts)
for std in ibc eurocode uk-regs accessibility; do
  "$bim" validate "$house" --standard "$std" --json >"$tmp/val-$std.json" || fail "bim validate --standard $std failed"
done

# 2. Hard & soft clash check (0 hard clashes)
"$bim" clash "$house" --json >"$tmp/clash.json" || fail "bim clash failed"

# 3. Engine solves (arch, struct, mep)
"$bim" solve "$house" --trade arch --json >"$tmp/src.arch.json" || fail "arch solve failed"
"$bim" solve "$house" --trade struct --json >"$tmp/src.struct.json" || fail "struct solve failed"
"$bim" solve "$house" --trade mep --json >"$tmp/src.mep.json" || fail "mep solve failed"

# 4. IFC4 + ifcJSON export & symmetric IFC4 round-trip
"$bim" export "$house" --format ifc --out "$tmp/oakridge.ifc" >/dev/null || fail "IFC4 export failed"
"$bim" export "$house" --format ifcjson --out "$tmp/oakridge.ifcjson" >/dev/null || fail "ifcJSON export failed"
"$bim" init "$tmp/rt" >/dev/null || fail "bim init rt failed"
"$bim" import "$tmp/rt" "$tmp/oakridge.ifc" >/dev/null || fail "IFC4 round-trip import failed"
"$bim" solve "$tmp/rt" --trade arch --json >"$tmp/rt.arch.json" || fail "rt arch solve failed"

# 5. Binary GLB export + Khronos gltf-validator (0 errors)
"$bim" export "$house" --format glb --out "$tmp/oakridge.glb" >/dev/null || fail "GLB export failed"
[ -s "$tmp/oakridge.glb" ] || fail "GLB export empty"
node --input-type=module -e "
import fs from 'node:fs';
import { createRequire } from 'node:module';
const require = createRequire(import.meta.url);
const validator = require('./.oracles/node/node_modules/gltf-validator');
const buf = fs.readFileSync('$tmp/oakridge.glb');
if (buf.subarray(0, 4).toString('ascii') !== 'glTF') {
  console.error('JUDGE FAIL: missing binary glTF magic header');
  process.exit(1);
}
const report = await validator.validateBytes(new Uint8Array(buf));
if (report.issues.numErrors > 0) {
  console.error('JUDGE FAIL: gltf-validator errors:', report.issues.messages.filter(m => m.severity === 0).slice(0, 5));
  process.exit(1);
}
console.log('  [ok] GLB magic + gltf-validator 0 errors (' + buf.length + ' bytes, warnings=' + report.issues.numWarnings + ')');
" || fail "GLB validation failed"

# 6. ISO 19650 sheets (A101 & A201) across SVG, PDF, DXF
for sh in A101 A201; do
  for fmt in svg pdf dxf; do
    "$bim" sheet "$house" "$house/sheets/$sh.json" --format "$fmt" --out "$tmp/$sh.$fmt" >/dev/null || fail "$sh $fmt sheet failed"
  done
done

# 7. Native wgpu presentation renders + Playwright WebGL2 parity renders
node judges/T20.1/check_visual.mjs "$bim" "$house" "$tmp" || fail "T20.1 visual capture failed"

# 8. Python external-oracle checks (schema v3, code packs, clashes, engines, IFC4, sheets, visual parity)
"$py" -I -B judges/T20.1/check.py "$bim" "$house" "$tmp" || fail "T20.1 Python checks failed"

# 9. Live Studio v3 UI check connected via `bim sync serve`
node judges/T20.1/check_studio.mjs "$bim" "$house" "$tmp" || fail "T20.1 Studio check failed"

echo "T20.1 judge: all checks passed"
