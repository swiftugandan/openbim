import { build } from "esbuild";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const dir = path.dirname(fileURLToPath(import.meta.url));
const outdir = path.join(dir, "dist");

fs.rmSync(outdir, { recursive: true, force: true });
fs.mkdirSync(outdir, { recursive: true });

await build({
  entryPoints: [path.join(dir, "src/index.ts")],
  outfile: path.join(outdir, "index.js"),
  bundle: true,
  format: "esm",
  platform: "browser",
  target: ["es2022"],
  sourcemap: false,
  minify: false,
  treeShaking: true,
  logLevel: "warning",
});

await build({
  entryPoints: [path.join(dir, "src/worker.ts")],
  outfile: path.join(outdir, "worker.js"),
  bundle: true,
  format: "esm",
  platform: "browser",
  target: ["es2022"],
  external: ["../pkg-web/bim_wasm.js"],
  sourcemap: false,
  minify: false,
  treeShaking: true,
  logLevel: "warning",
});
