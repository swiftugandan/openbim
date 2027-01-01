// Resolve oracle npm packages installed by loop/setup.sh into .oracles/node.
import fs from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";
import path from "node:path";

export const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const require = createRequire(path.join(ROOT, ".oracles/node/package.json"));

/** Import an oracle package (ESM or CJS) by name, e.g. await oracle("playwright-core"). */
export async function oracle(name) {
  const mod = await import(pathToFileURL(require.resolve(name)).href);
  // CommonJS packages arrive wrapped in `default`; expose their exports directly.
  return mod.default && typeof mod.default === "object" ? { ...mod.default, ...mod } : mod;
}

const CHROME_CANDIDATES = [
  process.env.CHROME_BIN,
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/google-chrome-stable",
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
  "/usr/bin/chromium-browser",
].filter(Boolean);

/** Path to the system Chrome that Playwright drives (no browser download). */
export const CHROME = CHROME_CANDIDATES.find((p) => fs.existsSync(p)) ?? CHROME_CANDIDATES[0];

/** Extra Chromium flags needed in headless Linux containers (empty on macOS). */
export const CHROME_ARGS = process.platform === "linux" ? ["--no-sandbox", "--disable-dev-shm-usage"] : [];
