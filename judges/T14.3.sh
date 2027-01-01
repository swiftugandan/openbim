#!/usr/bin/env bash
# Verification for T14.3: Golden visual, interop, and engineering gate on examples/oakridge-house/.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"
[ -d .oracles/node/node_modules/playwright-core ] || fail "playwright-core oracle missing"
[ -d .oracles/node/node_modules/gltf-validator ] || fail "gltf-validator oracle missing"
[ -d examples/oakridge-house ] || fail "examples/oakridge-house missing"

cargo build -q -p bim-cli || fail "cargo build -p bim-cli failed"
bim="$CARGO_TARGET_DIR/debug/bim"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

house="examples/oakridge-house"

# 1. Validate against all 4 real code packs
for std in ibc eurocode uk-regs accessibility; do
  "$bim" validate "$house" --standard "$std" --json >"$tmp/val-$std.json" || fail "bim validate --standard $std failed"
done

# 2. Clash check (0 hard clashes)
"$bim" clash "$house" --json >"$tmp/clash.json" || fail "bim clash failed"

# 3. IFC4 export + round-trip
"$bim" export "$house" --format ifc --out "$tmp/oakridge.ifc" >/dev/null || fail "IFC4 export failed"
"$bim" init "$tmp/rt" >/dev/null || fail "bim init rt failed"
"$bim" import "$tmp/rt" "$tmp/oakridge.ifc" >/dev/null || fail "IFC4 round-trip import failed"
"$bim" solve "$house" --trade arch --json >"$tmp/src.arch.json" || fail "src arch solve failed"
"$bim" solve "$tmp/rt" --trade arch --json >"$tmp/rt.arch.json" || fail "rt arch solve failed"

# 4. GLB export + Khronos gltf-validator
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
" || fail "GLB validation failed"

# 5. Sheet exports (A101 / A201) if sheet configs exist
if [ -f "$house/sheets/A101.json" ]; then
  "$bim" sheet "$house" "$house/sheets/A101.json" --format pdf --out "$tmp/A101.pdf" >/dev/null || fail "A101 pdf sheet failed"
  "$bim" sheet "$house" "$house/sheets/A101.json" --format dxf --out "$tmp/A101.dxf" >/dev/null || fail "A101 dxf sheet failed"
fi
if [ -f "$house/sheets/A201.json" ]; then
  "$bim" sheet "$house" "$house/sheets/A201.json" --format pdf --out "$tmp/A201.pdf" >/dev/null || fail "A201 pdf sheet failed"
  "$bim" sheet "$house" "$house/sheets/A201.json" --format dxf --out "$tmp/A201.dxf" >/dev/null || fail "A201 dxf sheet failed"
fi

# 6. Presentation render still
"$bim" render "$house" --eye -11.5,-11.5,7.2 --target 5.5,4.3,2.8 --size 1280x800 --sun 215,38 --quality presentation --style realistic --out "$tmp/hero.png" >/dev/null || fail "bim render failed"
[ -s "$tmp/hero.png" ] || fail "render output empty"

# 7. Python external-oracle checks (code packs, clashes, IFC4, sheets, render stats)
"$py" -I -B judges/T14.3/check.py "$tmp" || fail "T14.3 Python checks failed"

# 8. Live Studio UI check if dist is built
if [ -f apps/studio/dist/index.html ]; then
  node judges/T14.3/check_studio.mjs || fail "T14.3 Studio check failed"
fi

echo "T14.3 judge: all checks passed"
