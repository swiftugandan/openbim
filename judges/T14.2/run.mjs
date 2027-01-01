// External-oracle judge for T14.2: Unified Studio UI in headless Chrome.
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const root = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../..");
const distDir = path.join(root, "apps/studio/dist");
const { chromium } = require(path.join(root, ".oracles/node/node_modules/playwright-core"));
const { AxeBuilder } = require(path.join(root, ".oracles/node/node_modules/@axe-core/playwright"));

function fail(msg) {
  console.error(`JUDGE FAIL: ${msg}`);
  process.exit(1);
}

function check(cond, msg) {
  if (!cond) fail(msg);
}

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".wasm": "application/wasm",
  ".svg": "image/svg+xml",
  ".json": "application/json",
  ".png": "image/png",
};

function startServer() {
  return new Promise((resolve) => {
    const server = http.createServer((req, res) => {
      const urlPath = (req.url || "/").split("?")[0];
      const rel = urlPath === "/" ? "index.html" : urlPath.replace(/^\/+/, "");
      const filePath = path.join(distDir, rel);
      if (!filePath.startsWith(distDir) || !fs.existsSync(filePath) || fs.statSync(filePath).isDirectory()) {
        res.writeHead(404);
        res.end("not found");
        return;
      }
      const ext = path.extname(filePath);
      res.writeHead(200, { "Content-Type": MIME[ext] || "application/octet-stream" });
      fs.createReadStream(filePath).pipe(res);
    });
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolve({ server, url: `http://127.0.0.1:${addr.port}/` });
    });
  });
}

async function run() {
  const { server, url } = await startServer();
  const browser = await chromium.launch({
    headless: true,
    executablePath: process.env.CHROME_BIN || undefined,
    args: ["--no-sandbox", "--disable-gpu-sandbox", "--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"],
  });
  const errors = [];
  try {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const page = await context.newPage();
    page.on("pageerror", (e) => errors.push(`pageerror: ${e.message}`));
    page.on("console", (m) => {
      if (m.type() === "error") errors.push(`console.error: ${m.text()}`);
    });

    await page.goto(url, { waitUntil: "networkidle" });
    await page.waitForSelector('[data-testid="status-bar"]', { timeout: 25000 });
    await page.waitForFunction(() => {
      const el = document.querySelector('[data-testid="status-bar"]');
      return el && /webgpu|webgl2/i.test(el.textContent || "");
    }, { timeout: 25000 });

    // 1. Verify all required v2 parametric authoring tool hooks exist
    const requiredTools = [
      "tool-wall",
      "tool-door",
      "tool-window",
      "tool-roof",
      "tool-stair",
      "tool-column",
      "tool-beam",
      "tool-space",
      "tool-grid",
      "tool-dimension",
    ];
    for (const id of requiredTools) {
      const count = await page.locator(`[data-testid="${id}"]`).count();
      check(count > 0, `missing required authoring tool hook: ${id}`);
    }

    // 2. Verify viewport & navigation hooks (bim-draw sheet-2d, fit-2d, units-picker, render-style)
    for (const id of ["viewport-3d", "sheet-2d", "fit-2d", "units-picker", "render-style"]) {
      const count = await page.locator(`[data-testid="${id}"]`).count();
      check(count > 0, `missing required viewport/nav hook: ${id}`);
    }

    // 3. Verify trade panel hooks
    for (const id of ["schedules-panel", "struct-panel", "mep-panel", "visibility-panel"]) {
      const count = await page.locator(`[data-testid="${id}"]`).count();
      check(count > 0, `missing required trade panel hook: ${id}`);
    }

    // 4. Exercise units-picker (mm / m / ft-in)
    const units = page.locator('[data-testid="units-picker"]').first();
    if (await units.evaluate((el) => el.tagName === "SELECT")) {
      for (const u of ["m", "ft-in", "mm"]) {
        await units.selectOption(u);
      }
    } else {
      await units.click();
    }

    // 5. Exercise fit-2d button
    await page.locator('[data-testid="fit-2d"]').first().click();

    // 6. Responsive overflow check at 1440x900
    const overflow1440 = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth + 1);
    check(!overflow1440, "horizontal overflow detected at 1440x900");

    // 7. axe-core accessibility check (0 serious/critical violations)
    const axe = await new AxeBuilder({ page }).analyze();
    const bad = axe.violations.filter((v) => v.impact === "serious" || v.impact === "critical");
    check(bad.length === 0, `axe-core found ${bad.length} serious/critical violation(s): ${bad.map((v) => v.id).join(", ")}`);

    // 8. Responsive overflow check at 390x844
    await page.setViewportSize({ width: 390, height: 844 });
    await page.waitForTimeout(200);
    const overflow390 = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth + 1);
    check(!overflow390, "horizontal overflow detected at 390x844");

    check(errors.length === 0, `console/page errors detected: ${errors.slice(0, 3).join(" | ")}`);
    console.log("T14.2 judge: all checks passed");
  } finally {
    await browser.close();
    server.close();
  }
}

run().catch((e) => fail(e.message || String(e)));
