import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createRequire } from "node:module";

const [, , repoRoot, oraclesDir, bimBin, tmpDir] = process.argv;
if (!repoRoot || !oraclesDir || !bimBin || !tmpDir) {
  console.error("usage: node judges/T30.1/studio_gate.mjs <repoRoot> <oraclesDir> <bimBin> <tmpDir>");
  process.exit(2);
}

const require = createRequire(import.meta.url);
const { chromium } = require(path.join(oraclesDir, "node/node_modules/playwright-core"));
const AxeBuilder = require(path.join(oraclesDir, "node/node_modules/@axe-core/playwright")).default;

const distDir = path.join(repoRoot, "apps/studio/dist");
const houseDir = path.join(repoRoot, "examples/oakridge-house");
const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".wasm": "application/wasm",
  ".svg": "image/svg+xml",
  ".json": "application/json",
  ".png": "image/png",
};

// Serve Studio dist WITHOUT COOP/COEP headers.
function startStaticServer() {
  return new Promise((resolve) => {
    const server = http.createServer((req, res) => {
      const cleanUrl = (req.url || "/").split("?")[0];
      const rel = cleanUrl === "/" ? "index.html" : cleanUrl.replace(/^\/+/, "");
      const filePath = path.join(distDir, rel);
      if (!filePath.startsWith(distDir) || !fs.existsSync(filePath) || fs.statSync(filePath).isDirectory()) {
        res.writeHead(404);
        res.end("not found");
        return;
      }
      res.writeHead(200, { "Content-Type": MIME[path.extname(filePath)] || "application/octet-stream" });
      fs.createReadStream(filePath).pipe(res);
    });
    server.listen(0, "127.0.0.1", () => resolve({ server, port: server.address().port }));
  });
}

function findChrome() {
  const candidates = [
    process.env.CHROME_BIN,
    "/usr/bin/google-chrome-stable",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
  ].filter(Boolean);
  for (const p of candidates) {
    if (fs.existsSync(p)) return p;
  }
  const pwDir = "/opt/ms-playwright";
  if (fs.existsSync(pwDir)) {
    for (const d of fs.readdirSync(pwDir).sort().reverse()) {
      if (d.startsWith("chromium_headless_shell-")) {
        const bin = path.join(pwDir, d, "chrome-headless-shell-linux64", "chrome-headless-shell");
        if (fs.existsSync(bin)) return bin;
      }
      if (d.startsWith("chromium-")) {
        const bin = path.join(pwDir, d, "chrome-linux64", "chrome");
        if (fs.existsSync(bin)) return bin;
      }
    }
  }
  return undefined;
}

// Launch live bim sync serve over TLS wss:// hosting a copy of oakridge-house.
const srvHouse = path.join(tmpDir, "studio_house");
fs.cpSync(houseDir, srvHouse, { recursive: true });
const certPath = path.join(tmpDir, "studio-cert.pem");
const keyPath = path.join(tmpDir, "studio-key.pem");
const authPath = path.join(tmpDir, "studio-auth.json");
fs.writeFileSync(
  authPath,
  JSON.stringify({
    tokens: {
      "tok-studio": {
        user: "studio",
        disciplines: ["arch", "struct", "mep", "site", "annotation"],
        role: "read",
        branches: ["main"],
      },
    },
  }),
);
const sslGen = spawnSync("openssl", [
  "req", "-x509", "-newkey", "rsa:2048", "-nodes",
  "-keyout", keyPath, "-out", certPath, "-days", "1",
  "-subj", "/CN=127.0.0.1", "-addext", "subjectAltName=IP:127.0.0.1",
]);
assert.equal(sslGen.status, 0, "openssl cert generation failed");

const bimSrv = spawn(bimBin, [
  "sync", "serve", srvHouse, "--port", "0",
  "--tls-cert", certPath, "--tls-key", keyPath, "--auth-config", authPath,
]);
const wssPort = await new Promise((resolve, reject) => {
  let buf = "";
  bimSrv.stdout.on("data", (chunk) => {
    buf += chunk.toString();
    const m = buf.match(/listening\s+(\d+)/);
    if (m) resolve(Number(m[1]));
  });
  bimSrv.stderr.on("data", (chunk) => process.stderr.write(chunk));
  bimSrv.on("exit", (code) => reject(new Error(`bim sync serve exited early (${code})`)));
});

const { server: staticServer, port: httpPort } = await startStaticServer();
let browser;
try {
  // Confirm zero COOP/COEP headers on static server response
  const hdr = await new Promise((resolve) => {
    http.get(`http://127.0.0.1:${httpPort}/`, (res) => {
      resolve(res.headers);
      res.resume();
    });
  });
  assert.ok(!hdr["cross-origin-opener-policy"], "must not set COOP header");
  assert.ok(!hdr["cross-origin-embedder-policy"], "must not set COEP header");

  browser = await chromium.launch({
    headless: true,
    executablePath: findChrome(),
    args: [
      "--no-sandbox",
      "--disable-dev-shm-usage",
      "--use-gl=angle",
      "--use-angle=swiftshader",
      "--enable-unsafe-swiftshader",
      "--ignore-gpu-blocklist",
      "--ignore-certificate-errors",
    ],
  });
  const context = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    ignoreHTTPSErrors: true,
  });
  const page = await context.newPage();
  const pageErrors = [];
  page.on("pageerror", (e) => pageErrors.push(e.message));

  await page.goto(`http://127.0.0.1:${httpPort}/?sync=wss://127.0.0.1:${wssPort}`, { waitUntil: "domcontentloaded" });
  const dlg = page.locator('[data-testid="auth-dialog"][open]');
  await page.waitForSelector('[data-testid="open-auth-dialog"]');
  if (!(await dlg.isVisible().catch(() => false))) {
    await page.click('[data-testid="open-auth-dialog"]').catch(() => {});
  }
  await page.waitForSelector('[data-testid="auth-dialog"][open]', { timeout: 10000 });
  await page.fill('[data-testid="auth-url"]', `wss://127.0.0.1:${wssPort}`);
  await page.fill('[data-testid="auth-token"]', "tok-studio");
  await page.fill('[data-testid="auth-branch"]', "main");
  await page.click('[data-testid="auth-connect"]');

  // Wait for Oakridge House phases/options to populate from live wss:// sync
  await page.waitForFunction(() => {
    const ph = document.querySelector('[data-testid="phase-picker"]');
    const opt = document.querySelector('[data-testid="option-picker"]');
    return ph && ph.options.length >= 3 && opt && opt.options.length >= 2;
  }, { timeout: 15000 });

  await page.click('[aria-label="Close authentication dialog"]');
  await page.selectOption('[data-testid="option-picker"]', "OPT_GARDEN_ROOM");
  await page.waitForTimeout(1000);

  // Run axe-core on live loaded Oakridge House Studio view
  const axe = await new AxeBuilder({ page }).analyze();
  const bad = axe.violations.filter((v) => v.impact === "serious" || v.impact === "critical");
  if (bad.length > 0) {
    console.error("axe-core details:", JSON.stringify(bad.map((v) => ({
      id: v.id,
      impact: v.impact,
      nodes: v.nodes.map((n) => ({ html: n.html, summary: n.failureSummary })),
    })), null, 2));
  }
  assert.equal(
    bad.length,
    0,
    `axe-core serious/critical violations: ${JSON.stringify(bad.map((v) => ({ id: v.id, impact: v.impact, nodes: v.nodes.length })))}`,
  );

  // Capture WebGL2 viewport canvas screenshot and inspect via visual_oracles.py
  const canvas = page.locator("canvas").first();
  await canvas.waitFor({ state: "visible", timeout: 10000 });
  const box = await canvas.boundingBox();
  assert.ok(box && box.width >= 100 && box.height >= 100, `invalid canvas bounding box: ${JSON.stringify(box)}`);
  const pngPath = path.join(tmpDir, "studio_webgl2.png");
  await page.screenshot({ path: pngPath, clip: box, animations: "disabled", timeout: 60000 });

  const pyBin = path.join(oraclesDir, "py/bin/python");
  const oracle = spawnSync(pyBin, ["-I", "-B", path.join(repoRoot, "judges/visual_oracles.py"), "--image", pngPath, "--json"], { encoding: "utf8" });
  if (oracle.status !== 0) {
    throw new Error(`visual_oracles failed on WebGL2 render:\n${oracle.stdout}\n${oracle.stderr}`);
  }

  assert.equal(pageErrors.length, 0, `unexpected page errors: ${pageErrors.join("; ")}`);
  console.log("    OK: Studio Playwright live oakridge-house (no COOP/COEP, 0 serious/critical axe, WebGL2 visual_oracles PASS)");
} finally {
  if (browser) await browser.close();
  staticServer.close();
  bimSrv.kill("SIGTERM");
}
