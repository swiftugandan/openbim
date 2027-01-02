#!/usr/bin/env bash
# Verification for T15.0: schema v3 atomic clean break (reject schema 2, accept schema 3 across
# CLI/WASM/MCP/Studio), 45 core kinds, v3 props, Session indices, and T3.1 cross-level isolation.
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="$PWD/.build/judges"
fail() { echo "JUDGE FAIL: $*" >&2; exit 1; }
py=.oracles/py/bin/python
[ -x "$py" ] || fail "missing oracle $py (run loop/setup.sh)"

cargo build -q -p bim-cli -p bim-mcp || fail "cargo build -p bim-cli -p bim-mcp failed"
bim="$CARGO_TARGET_DIR/debug/bim"
mcp="$CARGO_TARGET_DIR/debug/bim-mcp"

[ -f packages/bim-wasm/pkg-node/bim_wasm.js ] || fail "packages/bim-wasm/pkg-node not built (run packages/bim-wasm/build.sh)"
[ -f apps/studio/dist/index.html ] || fail "apps/studio/dist not built (run npm run build -w apps/studio)"

"$py" -I -B judges/T15.0/check.py "$bim" "$mcp" || fail "T15.0 python checks failed"
node --input-type=module -e '
import fs from "node:fs";
import { Model } from "./packages/bim-wasm/pkg-node/bim_wasm.js";
const fail = (m) => { console.error("JUDGE FAIL:", m); process.exit(1); };
let threw = false;
try {
  Model.fromOps(JSON.stringify({ schema: 3, ops: [{ op: "create", id: "L1", kind: "Level", props: { elevation: 0 } }] }));
} catch (e) {
  threw = true;
}
if (!threw) fail("WASM Model.fromOps accepted schema 3");
const m = Model.fromOps(JSON.stringify({
  schema: 4,
  ops: [
    { op: "create", id: "L1", kind: "Level", props: { elevation: 0, name: "Ground Floor" } },
    { op: "create", id: "M1", kind: "Material", props: { name: "brick" } },
    { op: "create", id: "R1", kind: "Roof", props: { level: { ref: "L1" } } },
    { op: "create", id: "RO1", kind: "RoofOpening", props: { host: { ref: "R1" }, boundary: [0,0,1,0,1,1,0,1] } },
    { op: "create", id: "CH1", kind: "Chimney", props: { level: { ref: "L1" }, height: 6.0, x: 0, y: 0, width: 0.8, depth: 0.6, material: { ref: "M1" } } },
    { op: "create", id: "SM1", kind: "SectionMarker", props: { label: "A", x1: 0, y1: 0, x2: 5, y2: 0 } },
  ]
}));
if (m.hash().length !== 16) fail("WASM Model.hash() invalid: " + m.hash());
console.log("WASM schema 4 OK:", m.hash());
'

bash judges/T3.1.sh || fail "T3.1 isolation invariance failed"
echo "T15.0 judge: all checks passed"
