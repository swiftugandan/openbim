// Live Studio v3 UI check for T20.1: connects Studio dist to examples/oakridge-house via `bim sync serve`.
// Verifies SchedulesPanel human-readable names/tags/glazing/BOQ, view-2d-picker switching across
// Plan / Elevation / Section / Sheet, inspector-tabs switching, 0 console/page errors,
// 0 horizontal overflow at 1440px and 390px, and 0 serious/critical axe-core violations.
import { spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const root = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../..");
const [bimBin, houseDir] = process.argv.slice(2);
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
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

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

function startStaticServer() {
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

function startSyncServe(dir) {
  return new Promise((resolve, reject) => {
    const proc = spawn(bimBin, ["sync", "serve", dir, "--port", "0"], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    let out = "";
    let err = "";
    const timer = setTimeout(() => {
      proc.kill();
      reject(new Error(`bim sync serve timed out; stderr=${err}`));
    }, 10000);
    proc.stdout.on("data", (d) => {
      out += d.toString();
      const m = out.match(/listening\s+(\d+)/);
      if (m) {
        clearTimeout(timer);
        resolve({ proc, port: Number(m[1]) });
      }
    });
    proc.stderr.on("data", (d) => { err += d.toString(); });
    proc.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`bim sync serve exited early (${code}): ${err}`));
    });
  });
}

async function assertNoAxeIssues(page, label) {
  const res = await new AxeBuilder({ page }).analyze();
  const bad = res.violations.filter((v) => v.impact === "serious" || v.impact === "critical");
  check(
    bad.length === 0,
    `axe-core (${label}) found ${bad.length} serious/critical violation(s): ${bad
      .map((v) => `${v.id} (${v.impact}: ${v.nodes.map((n) => n.target.join(",")).slice(0, 2).join(" | ")})`)
      .join("; ")}`,
  );
}

async function main() {
  const staticSrv = await startStaticServer();
  const syncSrv = await startSyncServe(houseDir);
  const browser = await chromium.launch({
    headless: true,
    executablePath: process.env.CHROME_BIN || undefined,
    args: ["--no-sandbox", "--disable-gpu-sandbox", "--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"],
  });
  const errors = [];
  try {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1, colorScheme: "light" });
    const page = await ctx.newPage();
    page.on("pageerror", (e) => errors.push(`pageerror: ${e.message}`));
    page.on("console", (m) => {
      if (m.type() === "error") errors.push(`console.error: ${m.text()}`);
    });

    await page.goto(`${staticSrv.url}?sync=ws://127.0.0.1:${syncSrv.port}`, { waitUntil: "networkidle" });
    await page.waitForSelector('[data-testid="inspector-tabs"]', { timeout: 25000 });
    await page.waitForFunction(() => {
      const el = document.querySelector('[data-testid="status-bar"]');
      return el && /webgpu|webgl2/i.test(el.textContent || "");
    }, { timeout: 25000 });
    await sleep(800);

    // 1. SchedulesPanel shows human-readable names, D01/W01 tags, BOQ units
    await page.locator('[data-testid="tab-schedules"]').click();
    await page.waitForSelector('[data-testid="schedules-panel"] table', { timeout: 10000 });
    const roomsTxt = await page.locator('[data-testid="schedules-panel"]').innerText();
    for (const name of ["Living Room", "Kitchen / Dining", "Bedroom 1 (Master)"]) {
      check(roomsTxt.includes(name), `SchedulesPanel rooms missing '${name}'`);
    }
    check(!roomsTxt.includes("SP_LIVING"), "SchedulesPanel rooms leaked raw ID SP_LIVING");
    await page.locator('[data-testid="schedules-tab-openings"]').click();
    const openTxt = await page.locator('[data-testid="schedules-panel"]').innerText();
    check(openTxt.includes("D01") && openTxt.includes("W01"), "SchedulesPanel openings missing D01/W01");
    await page.locator('[data-testid="schedules-tab-boq"]').click();
    const boqTxt = await page.locator('[data-testid="schedules-panel"]').innerText();
    for (const unit of ["m3", "m2", "m", "count"]) {
      check(boqTxt.includes(unit), `SchedulesPanel BOQ missing unit '${unit}'`);
    }

    // 2. view-2d-picker switches cleanly across Plan, Elevation, Section, and Sheet
    const picker = page.locator('[data-testid="view-2d-picker"]');
    check((await picker.count()) === 1, "missing view-2d-picker");
    for (const val of [
      "plan:L0_GROUND",
      "plan:L1_FIRST",
      "elevation:s",
      "elevation:n",
      "section:SEC_AA",
      "sheet:A101",
      "sheet:A201",
    ]) {
      await picker.selectOption(val);
      await sleep(300);
      check((await picker.inputValue()) === val, `view-2d-picker failed to switch to ${val}`);
    }
    await picker.selectOption("plan:L0_GROUND");
    await sleep(250);

    // 3. All 6 inspector-tabs switch cleanly
    for (const tabId of ["properties", "visibility", "schedules", "analysis", "catalogues", "collab"]) {
      await page.locator(`[data-testid="tab-${tabId}"]`).click();
      check(
        (await page.locator(`[data-testid="tab-${tabId}"]`).getAttribute("aria-selected")) === "true",
        `tab-${tabId} did not activate`,
      );
    }

    // 4. Zero horizontal overflow & 0 serious/critical axe-core violations at 1440px
    const ov1440 = await page.evaluate(() => ({
      doc: document.documentElement.scrollWidth,
      body: document.body.scrollWidth,
      vw: window.innerWidth,
    }));
    check(ov1440.doc <= ov1440.vw && ov1440.body <= ov1440.vw, `horizontal overflow at 1440px: ${JSON.stringify(ov1440)}`);
    await assertNoAxeIssues(page, "1440px Oakridge v3");

    // 5. Zero horizontal overflow & 0 serious/critical axe-core violations at 390px
    await page.setViewportSize({ width: 390, height: 844 });
    await sleep(400);
    const ov390 = await page.evaluate(() => ({
      doc: document.documentElement.scrollWidth,
      body: document.body.scrollWidth,
      vw: window.innerWidth,
    }));
    check(ov390.doc <= ov390.vw && ov390.body <= ov390.vw, `horizontal overflow at 390px: ${JSON.stringify(ov390)}`);
    await assertNoAxeIssues(page, "390px Oakridge v3");

    check(errors.length === 0, `Studio errors: ${errors.slice(0, 5).join(" | ")}`);
    console.log("  [ok] live Studio v3 check passed (SchedulesPanel, view-2d-picker, inspector-tabs, 0 overflow @1440/390, 0 axe violations, 0 errors)");
  } finally {
    await browser.close().catch(() => {});
    syncSrv.proc.kill();
    staticSrv.server.close();
  }
}

main().catch((e) => fail(e && e.stack ? e.stack : String(e)));
