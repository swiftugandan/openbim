import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import https from "node:https";
import path from "node:path";
import { createRequire } from "node:module";

const [, , repoRoot, tmpDir] = process.argv;
if (!repoRoot || !tmpDir) {
  console.error("usage: node judges/T29.2/judge.mjs <repoRoot> <tmpDir>");
  process.exit(2);
}

const require = createRequire(import.meta.url);
const { chromium } = require(path.join(repoRoot, ".oracles/node/node_modules/playwright-core"));
const AxeBuilder = require(path.join(repoRoot, ".oracles/node/node_modules/@axe-core/playwright")).default;

const distDir = path.join(repoRoot, "apps/studio/dist");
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

// Static HTTP server deliberately sending NO COOP/COEP headers.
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
      const ext = path.extname(filePath);
      res.writeHead(200, { "Content-Type": MIME[ext] || "application/octet-stream" });
      fs.createReadStream(filePath).pipe(res);
    });
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolve({ server, port: addr.port });
    });
  });
}

// ------------------------------------------------------------------ Minimal BIMS v3 wire codec
const MAGIC = Buffer.from("BIMS");
const PROTO_VER = 3;
const TAG_HELLO = 1;
const TAG_DELTA = 2;
const TAG_PUSH = 3;
const TAG_ACK = 4;
const TAG_AUTH_ERROR = 10;
const TAG_CHECKPOINT_RESET = 11;
const TAG_BRANCH_LIST = 12;
const TAG_BRANCH_REFS = 13;

function encU8(x) { const b = Buffer.alloc(1); b.writeUInt8(x); return b; }
function encU16(x) { const b = Buffer.alloc(2); b.writeUInt16LE(x); return b; }
function encU32(x) { const b = Buffer.alloc(4); b.writeUInt32LE(x >>> 0); return b; }
function encU64(x) { const b = Buffer.alloc(8); b.writeBigUInt64LE(BigInt(x)); return b; }
function encF64(x) { const b = Buffer.alloc(8); b.writeDoubleLE(x); return b; }
function encStr(s) { const sb = Buffer.from(s, "utf8"); return Buffer.concat([encU32(sb.length), sb]); }
function encHeader(tag) { return Buffer.concat([MAGIC, encU32(PROTO_VER), encU8(tag)]); }
function encVal(v) {
  if (typeof v === "number") return Buffer.concat([encU8(0), encF64(v)]);
  if (typeof v === "string") return Buffer.concat([encU8(1), encStr(v)]);
  if (typeof v === "boolean") return Buffer.concat([encU8(3), encU8(v ? 1 : 0)]);
  if (v && typeof v === "object" && "ref" in v) return Buffer.concat([encU8(2), encStr(v.ref)]);
  if (Array.isArray(v)) return Buffer.concat([encU8(4), encU32(v.length), ...v.map(encVal)]);
  throw new Error(`bad value: ${JSON.stringify(v)}`);
}
function encStampedCreate(counter, peer, id, kind) {
  return Buffer.concat([encU64(counter), encU32(peer), encU8(0), encStr(id), encStr(kind)]);
}
function encStampedSet(counter, peer, id, key, val) {
  return Buffer.concat([encU64(counter), encU32(peer), encU8(1), encStr(id), encStr(key), encVal(val)]);
}
function buildSampleOps() {
  let c = 1;
  const peer = 1;
  const ops = [];
  const create = (id, kind, props) => {
    ops.push(encStampedCreate(c++, peer, id, kind));
    for (const [k, v] of Object.entries(props)) {
      ops.push(encStampedSet(c++, peer, id, k, v));
    }
  };
  create("L0", "Level", { elevation: 0, name: "Ground" });
  create("MAT_c", "Material", { name: "concrete", conductivity: 1.4, density: 2400, embodied_carbon: 0.13, cost_rate: 120 });
  create("WT", "WallType", { layer_thickness: [0.2], layer_material: [{ ref: "MAT_c" }], layer_role: ["core"] });
  create("PH_EX", "Phase", { name: "Existing", order: 0 });
  create("PH_EXT", "Phase", { name: "Extension", order: 1 });
  create("OPT_A", "DesignOption", { name: "Option A", set: "Layout", is_primary: true });
  create("OPT_B", "DesignOption", { name: "Option B", set: "Layout", is_primary: false });
  create("T1", "ScheduleTask", { wbs: "1.1", name: "Substructure", start_day: 0, duration_days: 10 });
  create("T2", "ScheduleTask", { wbs: "1.2", name: "Superstructure", start_day: 10, duration_days: 20, predecessors: [{ ref: "T1" }] });
  create("W1", "Wall", { level: { ref: "L0" }, type: { ref: "WT" }, x1: 0, y1: 0, x2: 6, y2: 0, height: 3, phase_created: { ref: "PH_EX" }, wbs_task: { ref: "T2" } });
  create("W2", "Wall", { level: { ref: "L0" }, type: { ref: "WT" }, x1: 6, y1: 0, x2: 6, y2: 5, height: 3, phase_created: { ref: "PH_EX" }, wbs_task: { ref: "T2" } });
  create("W3", "Wall", { level: { ref: "L0" }, type: { ref: "WT" }, x1: 6, y1: 5, x2: 0, y2: 5, height: 3, phase_created: { ref: "PH_EX" }, wbs_task: { ref: "T2" } });
  create("W4", "Wall", { level: { ref: "L0" }, type: { ref: "WT" }, x1: 0, y1: 5, x2: 0, y2: 0, height: 3, phase_created: { ref: "PH_EX" }, wbs_task: { ref: "T2" } });
  create("S1", "Slab", { level: { ref: "L0" }, boundary: [0, 0, 6, 0, 6, 5, 0, 5], thickness: 0.2, phase_created: { ref: "PH_EX" }, wbs_task: { ref: "T1" } });
  return { ops, maxCounter: c - 1 };
}

function encodeWsFrame(payload, opcode = 0x2) {
  const len = payload.length;
  let header;
  if (len < 126) {
    header = Buffer.from([0x80 | opcode, len]);
  } else if (len < 65536) {
    header = Buffer.alloc(4);
    header[0] = 0x80 | opcode;
    header[1] = 126;
    header.writeUInt16BE(len, 2);
  } else {
    header = Buffer.alloc(10);
    header[0] = 0x80 | opcode;
    header[1] = 127;
    header.writeBigUInt64BE(BigInt(len), 2);
  }
  return Buffer.concat([header, payload]);
}

function parseHello(frame) {
  assert.equal(frame.subarray(0, 4).toString("ascii"), "BIMS");
  assert.equal(frame.readUInt32LE(4), PROTO_VER);
  assert.equal(frame.readUInt8(8), TAG_HELLO);
  let pos = 9;
  const peer = frame.readUInt32LE(pos); pos += 4;
  const tokTag = frame.readUInt8(pos++);
  let token = null;
  if (tokTag === 1) {
    const tlen = frame.readUInt32LE(pos); pos += 4;
    token = frame.subarray(pos, pos + tlen).toString("utf8"); pos += tlen;
  }
  const blen = frame.readUInt32LE(pos); pos += 4;
  const branch = frame.subarray(pos, pos + blen).toString("utf8"); pos += blen;
  const mode = frame.readUInt8(pos++);
  return { peer, token, branch, mode };
}

function startWssServer(cert, key) {
  const sample = buildSampleOps();
  return new Promise((resolve) => {
    const server = https.createServer({ cert, key }, (_req, res) => {
      res.writeHead(200);
      res.end("ok");
    });
    server.on("upgrade", (req, socket) => {
      const wsKey = req.headers["sec-websocket-key"];
      const accept = crypto
        .createHash("sha1")
        .update(`${wsKey}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
        .digest("base64");
      socket.write(
        `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`,
      );
      let buf = Buffer.alloc(0);
      let state = "hello";
      socket.on("data", (chunk) => {
        buf = Buffer.concat([buf, chunk]);
        while (buf.length >= 2) {
          const opcode = buf[0] & 0x0f;
          const masked = (buf[1] & 0x80) !== 0;
          let len = buf[1] & 0x7f;
          let offset = 2;
          if (len === 126) {
            if (buf.length < 4) return;
            len = buf.readUInt16BE(2);
            offset = 4;
          } else if (len === 127) {
            if (buf.length < 10) return;
            len = Number(buf.readBigUInt64BE(2));
            offset = 10;
          }
          const maskLen = masked ? 4 : 0;
          if (buf.length < offset + maskLen + len) return;
          const mask = masked ? buf.subarray(offset, offset + 4) : null;
          offset += maskLen;
          const payload = Buffer.from(buf.subarray(offset, offset + len));
          if (mask) {
            for (let i = 0; i < payload.length; i++) payload[i] ^= mask[i & 3];
          }
          buf = buf.subarray(offset + len);
          if (opcode === 0x8) { socket.end(); return; }
          if (opcode !== 0x2) continue;

          if (state === "hello") {
            const hello = parseHello(payload);
            if (!hello.token || hello.token !== "tok-ok") {
              socket.write(encodeWsFrame(Buffer.concat([encHeader(TAG_AUTH_ERROR), encU16(401), encStr("invalid authentication token")])));
              socket.end(encodeWsFrame(Buffer.alloc(0), 0x8));
              return;
            }
            if (hello.branch === "forbidden") {
              socket.write(encodeWsFrame(Buffer.concat([encHeader(TAG_AUTH_ERROR), encU16(403), encStr("user not authorized for branch forbidden")])));
              socket.end(encodeWsFrame(Buffer.alloc(0), 0x8));
              return;
            }
            state = "push";
            if (hello.branch === "reset") {
              // Emit CheckpointReset at horizon VV_c = {1: maxCounter}
              const vv = Buffer.concat([encU32(1), encU32(1), encU64(sample.maxCounter)]);
              const opsBuf = Buffer.concat([encU32(sample.ops.length), ...sample.ops]);
              const ckpt = Buffer.concat([
                vv,
                encU64(0x0102030405060708n),
                opsBuf,
                Buffer.alloc(32, 1),
                Buffer.alloc(32, 2),
                Buffer.alloc(64, 3),
              ]);
              const postOps = encU32(0);
              socket.write(encodeWsFrame(Buffer.concat([encHeader(TAG_CHECKPOINT_RESET), ckpt, postOps])));
            } else {
              const summary = Buffer.concat([encU32(1), encU32(1), encU64(sample.maxCounter), encU64(0xdeadbeefn)]);
              const opsBuf = Buffer.concat([encU32(sample.ops.length), ...sample.ops]);
              socket.write(encodeWsFrame(Buffer.concat([encHeader(TAG_DELTA), summary, opsBuf])));
            }
          } else if (state === "push") {
            assert.equal(payload.readUInt8(8), TAG_PUSH);
            state = "live";
            socket.write(encodeWsFrame(Buffer.concat([encHeader(TAG_ACK), encU32(0)])));
          } else if (state === "live" && payload.readUInt8(8) === TAG_BRANCH_LIST) {
            const branches = Buffer.concat([
              encU32(3),
              encStr("arch"), encStr("0123456789abcdef"), encU64(14),
              encStr("feat/roof"), encStr("abcdef0123456789"), encU64(7),
              encStr("main"), encStr("fedcba9876543210"), encU64(sample.maxCounter),
            ]);
            socket.write(encodeWsFrame(Buffer.concat([encHeader(TAG_BRANCH_REFS), branches])));
          }
        }
      });
    });
    server.listen(0, "127.0.0.1", () => {
      resolve({ server, port: server.address().port });
    });
  });
}

async function assertNoSeriousAxe(page, label) {
  const results = await new AxeBuilder({ page }).analyze();
  const bad = results.violations.filter((v) => v.impact === "serious" || v.impact === "critical");
  if (bad.length > 0) {
    console.error(
      `axe-core violations on ${label}:`,
      JSON.stringify(
        bad.map((v) => ({
          id: v.id,
          impact: v.impact,
          nodes: v.nodes.map((n) => ({ html: n.html, summary: n.failureSummary })),
        })),
        null,
        2,
      ),
    );
  }
  assert.equal(bad.length, 0, `${label}: expected 0 serious/critical axe-core violations, got ${bad.length}`);
}

async function assertNoOverflow(page, label) {
  const metrics = await page.evaluate(() => ({
    scrollW: document.documentElement.scrollWidth,
    innerW: window.innerWidth,
  }));
  assert.ok(
    metrics.scrollW <= metrics.innerW + 1,
    `${label}: horizontal overflow scrollWidth=${metrics.scrollW} > innerWidth=${metrics.innerW}`,
  );
}

const { server: staticServer, port: httpPort } = await startStaticServer();
const cert = fs.readFileSync(path.join(tmpDir, "cert.pem"));
const key = fs.readFileSync(path.join(tmpDir, "key.pem"));
const { server: wssServer, port: wssPort } = await startWssServer(cert, key);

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

let browser;
try {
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
    acceptDownloads: true,
    ignoreHTTPSErrors: true,
  });
  const page = await context.newPage();

  const pageErrors = [];
  page.on("pageerror", (e) => pageErrors.push(e.message));

  await page.goto(`http://127.0.0.1:${httpPort}/`, { waitUntil: "domcontentloaded" });
  await page.waitForSelector('[data-testid="sheet-2d"]');
  await page.waitForSelector('[data-testid="status-bar"]');
  await page.waitForTimeout(300);

  // Confirm NO COOP/COEP headers required.
  const isolated = await page.evaluate(() => window.crossOriginIsolated);
  assert.equal(isolated, false, "Studio must run without COOP/COEP (crossOriginIsolated=false)");

  // 1. Check all 10 required authoring tool buttons exist.
  const requiredTools = [
    "tool-roof-plane",
    "tool-roof-opening",
    "tool-chimney",
    "tool-railing",
    "tool-foundation",
    "tool-curtain-wall",
    "tool-section-marker",
    "tool-detail-marker",
    "tool-constraint",
    "tool-model-link",
  ];
  for (const tid of requiredTools) {
    const count = await page.locator(`[data-testid="${tid}"]`).count();
    assert.equal(count, 1, `missing required tool button ${tid}`);
  }

  // 2. End-to-end authoring of walls, slab, roof-plane, roof-opening, chimney, stair, railing,
  //    foundation, curtain-wall, section-marker, detail-marker, constraint, model-link.
  const plan = page.locator('[data-testid="sheet-2d"]');
  const box = await plan.boundingBox();
  assert.ok(box && box.width > 100 && box.height > 100, "sheet-2d box must be visible");
  const pt = (fx, fy) => ({ x: box.x + box.width * fx, y: box.y + box.height * fy });

  const clickPlan = async (fx, fy) => {
    const p = pt(fx, fy);
    await page.mouse.click(p.x, p.y);
  };

  // Wall & slab
  await page.click('[data-testid="tool-wall"]');
  await clickPlan(0.25, 0.25);
  await clickPlan(0.75, 0.25);
  await page.click('[data-testid="tool-wall"]');
  await clickPlan(0.75, 0.25);
  await clickPlan(0.75, 0.75);

  // Roof plane (3+ corners + Enter)
  await page.click('[data-testid="tool-roof-plane"]');
  await clickPlan(0.2, 0.2);
  await clickPlan(0.8, 0.2);
  await clickPlan(0.8, 0.8);
  await clickPlan(0.2, 0.8);
  await page.keyboard.press("Enter");

  // Roof opening (4 corners + Enter)
  await page.click('[data-testid="tool-roof-opening"]');
  await clickPlan(0.4, 0.4);
  await clickPlan(0.6, 0.4);
  await clickPlan(0.6, 0.6);
  await clickPlan(0.4, 0.6);
  await page.keyboard.press("Enter");

  // Chimney (1 click)
  await page.click('[data-testid="tool-chimney"]');
  await clickPlan(0.35, 0.35);

  // Stair (2 clicks)
  await page.click('[data-testid="tool-stair"]');
  await clickPlan(0.3, 0.6);
  await clickPlan(0.5, 0.6);

  // Railing (2 clicks)
  await page.click('[data-testid="tool-railing"]');
  await clickPlan(0.25, 0.7);
  await clickPlan(0.65, 0.7);

  // Foundation (clicks wall)
  await page.click('[data-testid="tool-foundation"]');
  await clickPlan(0.5, 0.25);

  // Curtain wall (2 clicks)
  await page.click('[data-testid="tool-curtain-wall"]');
  await clickPlan(0.25, 0.8);
  await clickPlan(0.75, 0.8);

  // Section marker (2 clicks)
  await page.click('[data-testid="tool-section-marker"]');
  await clickPlan(0.15, 0.5);
  await clickPlan(0.85, 0.5);

  // Detail marker (1 click)
  await page.click('[data-testid="tool-detail-marker"]');
  await clickPlan(0.6, 0.3);

  // Constraint (1 click)
  await page.click('[data-testid="tool-constraint"]');
  await clickPlan(0.5, 0.25);

  // Model link (1 click)
  await page.click('[data-testid="tool-model-link"]');
  await clickPlan(0.5, 0.5);

  const countText = await page.locator(".status-count").textContent();
  const elemCount = Number.parseInt(countText || "0", 10);
  assert.ok(elemCount >= 12, `expected >= 12 authored elements, got ${countText}`);

  // Layout & axe check on main view (1440px)
  await assertNoOverflow(page, "main 1440px");
  await assertNoSeriousAxe(page, "main 1440px");

  // 3. Analysis tab panels populated from worker
  await page.click('[data-testid="tab-analysis"]');
  await page.waitForSelector('[data-testid="energy-panel"]');
  await page.waitForFunction(() => {
    const e = document.querySelector('[data-testid="energy-panel"]')?.textContent || "";
    const c = document.querySelector('[data-testid="carbon-panel"]')?.textContent || "";
    const s = document.querySelector('[data-testid="schedule-4d-panel"]')?.textContent || "";
    return e.includes("kWh/m²") && c.includes("kgCO₂e") && s.includes("Total Cost");
  }, { timeout: 15000 });
  const diagText = await page.locator('[data-testid="diagnostics-panel"]').textContent();
  assert.ok(diagText && diagText.length > 0, "diagnostics-panel must be populated");
  await assertNoSeriousAxe(page, "analysis tab 1440px");

  // 4. Interactive Sheet Composer: drag, resize, scale change, PDF download via worker
  await page.click('[data-testid="toggle-sheet-composer"]');
  await page.waitForSelector('[data-testid="sheet-composer"]:not([hidden])');
  const vpCard = page.locator('[data-testid="composer-item-vp-plan"]');
  const vpBoxBefore = await vpCard.boundingBox();
  assert.ok(vpBoxBefore, "composer viewport card must be visible");

  // Drag card (within free sheet space so viewport & tables remain non-overlapping)
  await page.mouse.move(vpBoxBefore.x + vpBoxBefore.width * 0.5, vpBoxBefore.y + vpBoxBefore.height * 0.3);
  await page.mouse.down();
  await page.mouse.move(vpBoxBefore.x + vpBoxBefore.width * 0.5 - 12, vpBoxBefore.y + vpBoxBefore.height * 0.3 + 12);
  await page.mouse.up();
  await page.waitForTimeout(150);
  const vpBoxAfterDrag = await vpCard.boundingBox();
  assert.ok(Math.abs(vpBoxAfterDrag.x - vpBoxBefore.x) > 3, "sheet-composer drag must move viewport");

  // Resize card
  const handle = page.locator('[data-testid="composer-resize-vp-plan"]');
  const hBox = await handle.boundingBox();
  assert.ok(hBox, "resize handle must be visible");
  await page.mouse.move(hBox.x + 8, hBox.y + 8);
  await page.mouse.down();
  await page.mouse.move(hBox.x - 24, hBox.y - 18);
  await page.mouse.up();
  await page.waitForTimeout(150);
  const vpBoxAfterResize = await vpCard.boundingBox();
  assert.ok(Math.abs(vpBoxAfterResize.width - vpBoxAfterDrag.width) > 5, "sheet-composer resize must resize viewport");

  // ISO 5455 scale selector
  await page.selectOption('[data-testid="sheet-scale-select"]', "1:100");
  await page.waitForTimeout(300);
  const vpLabel = await vpCard.textContent();
  assert.ok(vpLabel && vpLabel.includes("1:100"), `expected viewport label to show 1:100, got ${vpLabel}`);

  await assertNoSeriousAxe(page, "sheet-composer 1440px");

  // Export PDF download via worker
  const dlPromise = page.waitForEvent("download", { timeout: 20000 }).catch(async (err) => {
    const status = await page.locator(".composer-status").textContent().catch(() => "");
    console.error("PDF export failed; composer-status =", status);
    throw err;
  });
  await page.click('[data-testid="export-pdf"]');
  const download = await dlPromise;
  const dlPath = path.join(tmpDir, "sheet.pdf");
  await download.saveAs(dlPath);
  const pdfBuf = fs.readFileSync(dlPath);
  assert.equal(pdfBuf.subarray(0, 8).toString("ascii"), "%PDF-1.7", "exported PDF must have %PDF-1.7 magic header");
  assert.ok(pdfBuf.length > 1000, `exported PDF too small: ${pdfBuf.length} bytes`);

  // Close sheet composer
  await page.click('[aria-label="Close Sheet Composer"]');

  // 5. wss:// in-protocol Hello auth: 401 -> 403 -> valid login -> branch-picker & phase/option switching -> CheckpointReset
  await page.click('[data-testid="open-auth-dialog"]');
  await page.waitForSelector('[data-testid="auth-dialog"][open]');
  await assertNoSeriousAxe(page, "auth-dialog 1440px");

  // 401 invalid token
  await page.fill('[data-testid="auth-url"]', `wss://127.0.0.1:${wssPort}`);
  await page.fill('[data-testid="auth-token"]', "wrong-token");
  await page.fill('[data-testid="auth-branch"]', "main");
  await page.click('[data-testid="auth-connect"]');
  await page.waitForSelector('[data-testid="auth-error"]:not([hidden])');
  const err401 = await page.locator('[data-testid="auth-error"]').textContent();
  assert.ok(err401 && err401.includes("401"), `expected 401 AuthError, got ${err401}`);

  // 403 forbidden branch
  await page.fill('[data-testid="auth-token"]', "tok-ok");
  await page.fill('[data-testid="auth-branch"]', "forbidden");
  await page.click('[data-testid="auth-connect"]');
  await page.waitForFunction(() => {
    const t = document.querySelector('[data-testid="auth-error"]')?.textContent || "";
    return t.includes("403");
  }, { timeout: 5000 });

  // Valid login on main
  await page.fill('[data-testid="auth-branch"]', "main");
  await page.click('[data-testid="auth-connect"]');
  await page.waitForFunction(() => {
    const sel = document.querySelector('[data-testid="branch-picker"]');
    return sel && sel.options.length >= 3;
  }, { timeout: 8000 });

  const branchOptions = await page.locator('[data-testid="branch-picker"] option').allTextContents();
  assert.ok(branchOptions.some((t) => t.includes("feat/roof")), `expected BranchRefs feat/roof, got ${branchOptions}`);

  // Phase & option pickers populated from synced model
  await page.selectOption('[data-testid="phase-picker"]', "PH_EX");
  await page.selectOption('[data-testid="option-picker"]', "OPT_A");

  // CheckpointReset on branch "reset"
  await page.fill('[data-testid="auth-branch"]', "reset");
  await page.click('[data-testid="auth-connect"]');
  await page.waitForSelector('[data-testid="checkpoint-reset-notice"]:not([hidden])', { timeout: 8000 });
  const resetText = await page.locator('[data-testid="checkpoint-reset-notice"]').textContent();
  assert.ok(resetText && resetText.toLowerCase().includes("checkpoint reset"), `expected CheckpointReset notice, got ${resetText}`);

  await page.click('[aria-label="Close authentication dialog"]');

  // 6. Responsive 390px mobile layout check
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(200);
  await assertNoOverflow(page, "main 390px");

  // Filter benign expected WS close messages during 401/403 test
  assert.equal(pageErrors.length, 0, `unexpected page errors: ${pageErrors.join("; ")}`);
  console.log("T29.2 browser judge checks passed");
} finally {
  if (browser) await browser.close();
  staticServer.close();
  wssServer.close();
}
