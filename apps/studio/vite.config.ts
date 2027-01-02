import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const rootDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(rootDir, "../..");

export default defineConfig({
  base: "./",
  resolve: {
    alias: {
      "bim-wasm": path.resolve(repoRoot, "packages/bim-wasm/pkg-web/bim_wasm.js"),
      "bim-wasm-client": path.resolve(repoRoot, "packages/bim-wasm/dist/index.js"),
      "web-viewport": path.resolve(repoRoot, "packages/web-viewport/dist/index.js"),
    },
  },
  worker: {
    format: "es",
  },
  optimizeDeps: {
    exclude: ["bim-wasm", "bim-wasm-client"],
  },
  server: {
    fs: {
      allow: [repoRoot],
    },
  },
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: true,
    assetsInlineLimit: 0,
    sourcemap: false,
  },
});
