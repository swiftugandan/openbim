#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CRATE="$ROOT/crates/bim-wasm"
OUT_NODE="$ROOT/packages/bim-wasm/pkg-node"
OUT_WEB="$ROOT/packages/bim-wasm/pkg-web"

mkdir -p "$ROOT/packages/bim-wasm"
rm -rf "$OUT_NODE" "$OUT_WEB"

wasm-pack build "$CRATE" --target nodejs --out-dir "$OUT_NODE" --release
wasm-pack build "$CRATE" --target web --out-dir "$OUT_WEB" --release

node - "$OUT_NODE" "$OUT_WEB" <<'EOF'
const fs = require("node:fs");
const path = require("node:path");

const [outNode, outWeb] = process.argv.slice(2);

function replaceOnce(text, needle, replacement, label) {
  const idx = text.indexOf(needle);
  if (idx === -1) {
    throw new Error(`Expected snippet not found in ${label}: ${JSON.stringify(needle)}`);
  }
  if (text.indexOf(needle, idx + needle.length) !== -1) {
    throw new Error(`Snippet matched multiple times in ${label}: ${JSON.stringify(needle)}`);
  }
  return text.slice(0, idx) + replacement + text.slice(idx + needle.length);
}

// pkg-node: export the instantiated WebAssembly.Memory synchronously alongside Model.
const nodeJsPath = path.join(outNode, "bim_wasm.js");
let nodeJs = fs.readFileSync(nodeJsPath, "utf8");
nodeJs = replaceOnce(
  nodeJs,
  "wasm.__wbindgen_start();\n",
  "wasm.__wbindgen_start();\nexports.memory = wasm.memory;\n",
  nodeJsPath
);
fs.writeFileSync(nodeJsPath, nodeJs);

const nodeDtsPath = path.join(outNode, "bim_wasm.d.ts");
let nodeDts = fs.readFileSync(nodeDtsPath, "utf8");
nodeDts = nodeDts.replace(
  "fonts: Uint8Array[] | null | undefined",
  "fonts?: Uint8Array[] | null",
);
if (!nodeDts.includes("export const memory:")) {
  nodeDts += "\nexport const memory: WebAssembly.Memory;\n";
}
fs.writeFileSync(nodeDtsPath, nodeDts);

// pkg-web: expose a live ESM `memory` binding populated when init / initSync finishes.
const webJsPath = path.join(outWeb, "bim_wasm.js");
let webJs = fs.readFileSync(webJsPath, "utf8");
webJs = replaceOnce(
  webJs,
  "let wasmModule, wasmInstance, wasm;\n",
  "let wasmModule, wasmInstance, wasm, memory;\n",
  webJsPath
);
webJs = replaceOnce(
  webJs,
  "    wasm = instance.exports;\n",
  "    wasm = instance.exports;\n    memory = wasm.memory;\n",
  webJsPath
);
webJs = replaceOnce(
  webJs,
  "export { initSync, __wbg_init as default };\n",
  "if (typeof process !== \"undefined\" && process.versions?.node && typeof process.getBuiltinModule === \"function\") {\n" +
    "  const __fs = process.getBuiltinModule(\"node:fs\");\n" +
    "  const __url = process.getBuiltinModule(\"node:url\");\n" +
    "  initSync({ module: __fs.readFileSync(__url.fileURLToPath(new URL(\"bim_wasm_bg.wasm\", import.meta.url))) });\n" +
    "}\n" +
    "export { initSync, memory, __wbg_init as default };\n",
  webJsPath
);
fs.writeFileSync(webJsPath, webJs);

const webDtsPath = path.join(outWeb, "bim_wasm.d.ts");
let webDts = fs.readFileSync(webDtsPath, "utf8");
webDts = webDts.replace(
  "fonts: Uint8Array[] | null | undefined",
  "fonts?: Uint8Array[] | null",
);
if (!webDts.includes("export const memory:")) {
  webDts += "\nexport const memory: WebAssembly.Memory;\n";
}
fs.writeFileSync(webDtsPath, webDts);

const webPkgPath = path.join(outWeb, "package.json");
const webPkg = JSON.parse(fs.readFileSync(webPkgPath, "utf8"));
webPkg.type = "module";
fs.writeFileSync(webPkgPath, `${JSON.stringify(webPkg, null, 2)}\n`);
EOF

if [ -x "$ROOT/node_modules/.bin/tsc" ] && [ -d "$ROOT/node_modules/esbuild" ]; then
  node "$ROOT/packages/bim-wasm/build.mjs"
  "$ROOT/node_modules/.bin/tsc" -p "$ROOT/packages/bim-wasm/tsconfig.json" --emitDeclarationOnly
fi

