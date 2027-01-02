// Verification judge for T19.2 (OpenBIM Studio v3 pro workspace).
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const root = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../..");
const bimBin = process.argv[2];
const tmpDir = process.argv[3];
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
async function until(fn, timeout = 12000, step = 150) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    try {
      const v = await fn();
      if (v) return v;
    } catch {
      // retry
    }
    await sleep(step);
  }
  return null;
}

function bim(args, opts = {}) {
  try {
    return execFileSync(bimBin, args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, ...opts });
  } catch (e) {
    if (opts.ok && opts.ok.includes(e.status)) return e.stdout || "";
    throw new Error(`bim ${args.join(" ")} failed (exit ${e.status}): ${e.stderr || e.message}`);
  }
}

function startStaticServer() {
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
    proc.stderr.on("data", (d) => {
      err += d.toString();
    });
    proc.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`bim sync serve exited early (${code}): ${err}`));
    });
  });
}

function initProject(name, opsDoc, sketchCmds) {
  const dir = path.join(tmpDir, name);
  fs.mkdirSync(dir, { recursive: true });
  bim(["init", dir]);
  if (opsDoc) {
    const f = path.join(tmpDir, `${name}-ops.json`);
    fs.writeFileSync(f, JSON.stringify(opsDoc));
    bim(["apply", dir, f]);
  }
  if (sketchCmds) {
    const f = path.join(tmpDir, `${name}-sketch.json`);
    fs.writeFileSync(f, JSON.stringify({ schema: 1, commands: sketchCmds }));
    bim(["sketch", dir, f]);
  }
  return dir;
}

function syncPeerSnapshot(peerDir, port) {
  bim(["sync", peerDir, `ws://127.0.0.1:${port}`]);
}

function showEntity(dir, id) {
  return JSON.parse(bim(["show", dir, id, "--json"]));
}

function listEntitiesFromIfcJson(dir) {
  const out = path.join(tmpDir, `export-${Math.random().toString(36).slice(2)}.json`);
  bim(["export", dir, "--format", "ifcjson", "--out", out]);
  const doc = JSON.parse(fs.readFileSync(out, "utf8"));
  const entities = new Map();
  for (const item of doc.data || []) {
    if (item.openbimEntity && item.openbimEntity.name) {
      entities.set(item.openbimEntity.name, item.openbimEntity);
    }
  }
  return entities;
}

const stripInternal = (props) =>
  Object.fromEntries(
    Object.entries(props)
      .filter(([k]) => !k.startsWith("_"))
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)),
  );

const MAIN_FIXTURE = {
  schema: 3,
  ops: [
    { op: "create", id: "L0", kind: "Level", props: { elevation: 0.0, name: "Ground Floor" } },
    { op: "create", id: "L1", kind: "Level", props: { elevation: 3.0, name: "First Floor" } },
    { op: "create", id: "M_BRICK", kind: "Material", props: { name: "brick", base_color: "#a84632", roughness: 0.85, texture: "brick", density: 1800, fc: 5000000, join_priority: 750, hatch_pattern: "brick" } },
    { op: "create", id: "M_CONC", kind: "Material", props: { name: "concrete", base_color: "#8b8f94", roughness: 0.8, density: 2400, fc: 25000000, bearing_capacity: 150000, join_priority: 600, hatch_pattern: "concrete" } },
    { op: "create", id: "WT_EXT", kind: "WallType", props: { layer_thickness: [0.2], layer_material: [{ ref: "M_BRICK" }], layer_role: ["core"] } },
    { op: "create", id: "W_S", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT_EXT" }, x1: 0, y1: 0, x2: 6, y2: 0, height: 3.0 } },
    { op: "create", id: "W_E", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT_EXT" }, x1: 6, y1: 0, x2: 6, y2: 4, height: 3.0 } },
    { op: "create", id: "W_N", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT_EXT" }, x1: 6, y1: 4, x2: 0, y2: 4, height: 3.0 } },
    { op: "create", id: "W_W", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT_EXT" }, x1: 0, y1: 4, x2: 0, y2: 0, height: 3.0 } },
    { op: "create", id: "SLAB_0", kind: "Slab", props: { level: { ref: "L0" }, boundary: [0, 0, 6, 0, 6, 4, 0, 4], thickness: 0.2, material: { ref: "M_CONC" } } },
    { op: "create", id: "FND_S", kind: "Foundation", props: { kind: "strip", host: { ref: "W_S" }, width: 0.6, depth: 0.5, thickness: 0.25, material: { ref: "M_CONC" } } },
    { op: "create", id: "DOOR_1", kind: "Opening", props: { host: { ref: "W_S" }, kind: "door", tag: "D01", offset: 1.2, width: 0.9, height: 2.1, sill: 0.0 } },
    { op: "create", id: "WIN_1", kind: "Opening", props: { host: { ref: "W_S" }, kind: "window", tag: "W01", offset: 3.4, width: 1.5, height: 1.2, sill: 0.9 } },
    { op: "create", id: "SPC_1", kind: "Space", props: { level: { ref: "L0" }, x: 3.0, y: 2.0, name: "Living Room", use: "living" } },
    { op: "create", id: "SYS_CW", kind: "MepSystem", props: { name: "Cold Water", service: "cold_water", medium: "water", density: 998.2, viscosity: 0.001 } },
    { op: "create", id: "P_CW_SRC", kind: "Port", props: { system: { ref: "SYS_CW" }, x: 0.6, y: 0.6, z: 1.0, kind: "source", pressure: 300000 } },
    { op: "create", id: "P_CW_SNK", kind: "Port", props: { system: { ref: "SYS_CW" }, x: 5.2, y: 3.2, z: 1.0, kind: "sink", flow: 0.0008 } },
    { op: "create", id: "SYS_EL", kind: "MepSystem", props: { name: "Power", service: "electrical", medium: "electricity" } },
    { op: "create", id: "P_EL_SRC", kind: "Port", props: { system: { ref: "SYS_EL" }, x: 0.6, y: 3.4, z: 1.5, kind: "source", pressure: 230 } },
    { op: "create", id: "P_EL_SNK", kind: "Port", props: { system: { ref: "SYS_EL" }, x: 5.4, y: 0.6, z: 0.5, kind: "sink", flow: 1.0 } },
  ],
};

const PAINT_CATALOG = {
  catalog: "oakridge",
  version: "2027.1",
  manufacturer: "Oakridge Architectural Supply",
  products: [
    {
      sku: "BRK-RED",
      category: "wall_finish",
      name: "Red facing brick finish",
      props: {
        colour: "#a84632",
        roughness: 0.82,
        metallic: 0.02,
        hatch_pattern: "brick",
        coats: 1,
      },
    },
  ],
};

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
  const mainDir = initProject("main", MAIN_FIXTURE);
  const peerMain = initProject("peer-main");
  const archRef = JSON.parse(bim(["solve", mainDir, "--trade", "arch", "--json"]));
  const structRef = JSON.parse(bim(["solve", mainDir, "--trade", "struct", "--json"]));
  check(archRef.rooms.length > 0, "fixture has no arch rooms");
  check(structRef.walls.length > 0 && structRef.foundations.length > 0, "fixture needs structural walls and foundations");

  const paintDir = initProject(
    "paint",
    { schema: 3, ops: [{ op: "create", id: "L0", kind: "Level", props: { elevation: 0.0 } }] },
    [
      { op: "rect", shape: "BOX", corner: [0, 0, 0], u: [2, 0, 0], v: [0, 2, 0] },
      { op: "pushpull", shape: "BOX", face: 1, distance: 1.5 },
    ],
  );
  const peerPaint = initProject("peer-paint");
  const catFile = path.join(tmpDir, "catalog.json");
  fs.writeFileSync(catFile, JSON.stringify(PAINT_CATALOG));

  // Reference project with CLI `bim catalog use` for exact Material/Product parity check.
  const catRefDir = initProject("catref");
  fs.mkdirSync(path.join(catRefDir, "catalogs", "oakridge"), { recursive: true });
  fs.writeFileSync(path.join(catRefDir, "catalogs", "oakridge", "catalog.json"), JSON.stringify(PAINT_CATALOG));
  bim(["catalog", "use", catRefDir, "oakridge:BRK-RED"]);
  const wantProd = stripInternal(showEntity(catRefDir, "oakridge:BRK-RED").props);
  const wantMat = stripInternal(showEntity(catRefDir, "oakridge:BRK-RED:mat").props);

  const staticSrv = await startStaticServer();
  const syncMain = await startSyncServe(mainDir);
  const syncPaint = await startSyncServe(paintDir);
  const browser = await chromium.launch({
    headless: true,
    executablePath: process.env.CHROME_BIN || undefined,
    args: ["--no-sandbox", "--disable-gpu-sandbox", "--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"],
  });

  const errors = [];
  try {
    // =========================================================================
    // Part A: Main Studio v3 workspace checks (1440x900 + 390x844)
    // =========================================================================
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1, colorScheme: "light" });
    const page = await ctx.newPage();
    page.on("pageerror", (e) => errors.push(`main pageerror: ${e.message}`));
    page.on("console", (m) => {
      if (m.type() === "error") errors.push(`main console.error: ${m.text()}`);
    });

    await page.goto(`${staticSrv.url}?sync=ws://127.0.0.1:${syncMain.port}`, { waitUntil: "networkidle" });
    await page.waitForSelector('[data-testid="inspector-tabs"]', { timeout: 25000 });
    await page.waitForFunction(() => {
      const el = document.querySelector('[data-testid="status-bar"]');
      return el && /webgpu|webgl2/i.test(el.textContent || "");
    }, { timeout: 25000 });
    await sleep(600);

    // 1. Verify required T19.2 hooks exist.
    for (const id of [
      "inspector-tabs",
      "inspector-collapse",
      "splitter-views",
      "splitter-inspector",
      "tool-port",
      "tool-segment",
      "route-mep",
    ]) {
      check((await page.locator(`[data-testid="${id}"]`).count()) === 1, `missing data-testid="${id}"`);
    }

    // 2. Verify all 6 inspector tabs exist with zero label truncation at 1440px.
    const tabLabels = await page.locator('[data-testid="inspector-tabs"] [role="tab"]').evaluateAll((els) =>
      els.map((el) => ({
        text: el.textContent.trim(),
        truncated: el.scrollWidth > el.clientWidth + 1,
      })),
    );
    const expectedTabs = ["Properties", "Visibility", "Schedules", "Analysis", "Catalogues", "Collab"];
    check(
      JSON.stringify(tabLabels.map((t) => t.text)) === JSON.stringify(expectedTabs),
      `unexpected inspector tabs: ${JSON.stringify(tabLabels)}`,
    );
    for (const t of tabLabels) {
      check(!t.truncated, `inspector tab label "${t.text}" is truncated at 1440px`);
    }

    // 3. Keyboard navigation on tabs (ArrowRight from Properties -> Visibility).
    await page.locator('[data-testid="tab-properties"]').focus();
    await page.keyboard.press("ArrowRight");
    check(
      (await page.locator('[data-testid="tab-visibility"]').getAttribute("aria-selected")) === "true",
      "ArrowRight on inspector-tabs did not select Visibility tab",
    );

    // 4. SchedulesPanel: human-readable room names (space_name), exact glazing ratio, opening tags, BOQ units, zero truncation.
    await page.locator('[data-testid="tab-schedules"]').click();
    await page.waitForSelector('[data-testid="schedules-panel"] table', { timeout: 8000 });
    const roomsText = await page.locator('[data-testid="schedules-panel"]').innerText();
    check(roomsText.includes("Living Room"), `SchedulesPanel rooms missing space_name 'Living Room': ${roomsText}`);
    const expectedGlazingPct = `${(archRef.rooms[0].glazing_ratio * 100).toFixed(1)}%`;
    check(
      roomsText.includes(expectedGlazingPct),
      `SchedulesPanel rooms missing glazing ratio '${expectedGlazingPct}': ${roomsText}`,
    );
    const truncatedRoomCells = await page.locator('[data-testid="schedules-panel"] td, [data-testid="schedules-panel"] th').evaluateAll((els) =>
      els.filter((el) => el.scrollWidth > el.clientWidth + 1).map((el) => el.textContent.trim()),
    );
    check(truncatedRoomCells.length === 0, `SchedulesPanel rooms truncated cells at 1440px: ${truncatedRoomCells.join(", ")}`);

    // Openings tab -> D01 / W01 tags
    await page.locator('[data-testid="schedules-tab-openings"]').click();
    const openingsText = await page.locator('[data-testid="schedules-panel"]').innerText();
    check(openingsText.includes("D01") && openingsText.includes("W01"), `SchedulesPanel openings missing tags D01/W01: ${openingsText}`);

    // BOQ tab -> physical units from archRef.boq
    await page.locator('[data-testid="schedules-tab-boq"]').click();
    const boqText = await page.locator('[data-testid="schedules-panel"]').innerText();
    const unitsInRef = [...new Set(archRef.boq.map((b) => b.unit).filter(Boolean))];
    check(unitsInRef.length > 0, "archRef.boq has no units");
    for (const u of unitsInRef) {
      check(boqText.includes(u), `SchedulesPanel BOQ missing unit '${u}': ${boqText}`);
    }
    const truncatedBoqCells = await page.locator('[data-testid="schedules-panel"] td, [data-testid="schedules-panel"] th').evaluateAll((els) =>
      els.filter((el) => el.scrollWidth > el.clientWidth + 1).map((el) => el.textContent.trim()),
    );
    check(truncatedBoqCells.length === 0, `SchedulesPanel BOQ truncated cells at 1440px: ${truncatedBoqCells.join(", ")}`);

    await assertNoAxeIssues(page, "1440px Schedules");

    // 5. Analysis tab: StructPanel walls[]/foundations[], MepPanel disconnected port warnings skipping electricity.
    await page.locator('[data-testid="tab-analysis"]').click();
    await sleep(300);
    const structText = await page.locator('[data-testid="struct-panel"]').innerText();
    check(structText.includes("W_S"), `struct-panel missing load-bearing wall W_S: ${structText}`);
    check(structText.includes("FND_S"), `struct-panel missing foundation FND_S bearing check: ${structText}`);
    check(structText.toLowerCase().includes("bearing"), `struct-panel missing bearing pressure heading: ${structText}`);

    const mepWarn = page.locator('[data-testid="mep-disconnected-warnings"]');
    check((await mepWarn.count()) === 1, "mep-panel missing disconnected port warnings banner");
    const warnText = await mepWarn.innerText();
    check(
      warnText.includes("P_CW_SRC") && warnText.includes("P_CW_SNK"),
      `mep-panel disconnected warnings missing cold-water ports: ${warnText}`,
    );
    check(
      !warnText.includes("P_EL_SRC") && !warnText.includes("P_EL_SNK"),
      `mep-panel disconnected warnings must skip medium=electricity ports: ${warnText}`,
    );
    await assertNoAxeIssues(page, "1440px Analysis");

    // 6. Trigger route-mep ribbon tool -> synthesizes segments & solves SYS_CW, clearing its disconnected warning!
    await page.locator('[data-testid="route-mep"]').click();
    const routedDone = await until(async () => {
      const txt = await page.locator('[data-testid="mep-panel"]').innerText();
      return txt.includes("Continuity residual:") && !txt.includes("Disconnected port") ? txt : null;
    }, 10000);
    check(routedDone, `route-mep did not synthesize/solve SYS_CW (mep-panel: ${await page.locator('[data-testid="mep-panel"]').innerText()})`);
    check(routedDone.includes("DN"), `mep-panel missing nominal pipe sizing (DN*): ${routedDone}`);
    check(routedDone.includes("kPa"), `mep-panel missing port pressures (kPa): ${routedDone}`);

    // Confirm synthesized segment(s) synced back to the server!
    const afterRoute = await until(() => {
      syncPeerSnapshot(peerMain, syncMain.port);
      const ents = listEntitiesFromIfcJson(peerMain);
      const segs = [...ents.values()].filter((e) => e.kind === "Segment");
      return segs.length > 0 ? segs : null;
    }, 10000, 300);
    check(afterRoute && afterRoute.length > 0, "route-mep did not commit synthesized Segment entities to sync server");

    // 7. Interactive tool-port -> tool-segment authoring inside Studio!
    await page.locator('[data-testid="fit-2d"]').click();
    await sleep(200);
    const box2d = await page.locator('[data-testid="sheet-2d"]').boundingBox();
    check(box2d && box2d.width > 200 && box2d.height > 150, "sheet-2d bounding box too small");
    const prePorts = [...listEntitiesFromIfcJson(peerMain).values()].filter((e) => e.kind === "Port").length;
    const preSegs = [...listEntitiesFromIfcJson(peerMain).values()].filter((e) => e.kind === "Segment").length;

    const ptA = [box2d.x + box2d.width * 0.35, box2d.y + box2d.height * 0.45];
    const ptB = [box2d.x + box2d.width * 0.65, box2d.y + box2d.height * 0.55];
    await page.locator('[data-testid="tool-port"]').click();
    await page.mouse.click(ptA[0], ptA[1]);
    await sleep(150);
    await page.mouse.click(ptB[0], ptB[1]);

    const afterPorts = await until(() => {
      syncPeerSnapshot(peerMain, syncMain.port);
      const ports = [...listEntitiesFromIfcJson(peerMain).values()].filter((e) => e.kind === "Port");
      return ports.length >= prePorts + 2 ? ports.length : null;
    }, 10000, 300);
    check(afterPorts, `tool-port did not create 2 new Port entities (had ${prePorts})`);

    await page.locator('[data-testid="tool-segment"]').click();
    await page.mouse.click(ptA[0], ptA[1]);
    await sleep(150);
    await page.mouse.click(ptB[0], ptB[1]);

    const afterSegs = await until(() => {
      syncPeerSnapshot(peerMain, syncMain.port);
      const segs = [...listEntitiesFromIfcJson(peerMain).values()].filter((e) => e.kind === "Segment");
      return segs.length >= preSegs + 1 ? segs.length : null;
    }, 10000, 300);
    check(afterSegs, `tool-segment did not create a new Segment connecting the two ports (had ${preSegs})`);

    // 8. Tab switching + collapse toggle + draggable pane splitters.
    for (const tabId of ["properties", "visibility", "schedules", "analysis", "catalogues", "collab"]) {
      await page.locator(`[data-testid="tab-${tabId}"]`).click();
      check(
        (await page.locator(`[data-testid="tab-${tabId}"]`).getAttribute("aria-selected")) === "true",
        `tab-${tabId} did not activate`,
      );
    }
    const collapseBtn = page.locator('[data-testid="inspector-collapse"]');
    const wExpanded = (await page.locator(".studio-inspector").boundingBox()).width;
    await collapseBtn.click();
    await sleep(150);
    check((await collapseBtn.getAttribute("aria-expanded")) === "false", "collapse button did not set aria-expanded=false");
    const wCollapsed = (await page.locator(".studio-inspector").boundingBox()).width;
    check(wCollapsed < wExpanded * 0.3, `collapsing dock did not shrink it (${wCollapsed} vs ${wExpanded})`);
    await collapseBtn.click();
    await sleep(150);
    check((await collapseBtn.getAttribute("aria-expanded")) === "true", "re-expanding dock failed");

    // Drag view splitter and inspector splitter
    const v3Before = (await page.locator('[data-testid="viewport-3d"]').boundingBox()).width;
    const sv = await page.locator('[data-testid="splitter-views"]').boundingBox();
    await page.mouse.move(sv.x + sv.width / 2, sv.y + sv.height / 2);
    await page.mouse.down();
    await page.mouse.move(sv.x + sv.width / 2 - 90, sv.y + sv.height / 2, { steps: 6 });
    await page.mouse.up();
    await sleep(150);
    const v3After = (await page.locator('[data-testid="viewport-3d"]').boundingBox()).width;
    check(v3After < v3Before - 40, `dragging splitter-views did not resize viewport-3d (${v3Before} -> ${v3After})`);

    const inspBefore = (await page.locator(".studio-inspector").boundingBox()).width;
    const si = await page.locator('[data-testid="splitter-inspector"]').boundingBox();
    await page.mouse.move(si.x + si.width / 2, si.y + si.height / 2);
    await page.mouse.down();
    await page.mouse.move(si.x + si.width / 2 - 80, si.y + si.height / 2, { steps: 6 });
    await page.mouse.up();
    await sleep(150);
    const inspAfter = (await page.locator(".studio-inspector").boundingBox()).width;
    check(inspAfter > inspBefore + 40, `dragging splitter-inspector did not resize inspector (${inspBefore} -> ${inspAfter})`);

    // 9. Overflow & axe-core at 1440x900 and 390x844
    await page.locator('[data-testid="tab-schedules"]').click();
    const ov1440 = await page.evaluate(() => ({
      doc: document.documentElement.scrollWidth,
      body: document.body.scrollWidth,
      vw: window.innerWidth,
    }));
    check(ov1440.doc <= ov1440.vw && ov1440.body <= ov1440.vw, `horizontal overflow at 1440px: ${JSON.stringify(ov1440)}`);
    await assertNoAxeIssues(page, "1440px post-resize");

    await page.setViewportSize({ width: 390, height: 844 });
    await sleep(350);
    const ov390 = await page.evaluate(() => ({
      doc: document.documentElement.scrollWidth,
      body: document.body.scrollWidth,
      vw: window.innerWidth,
    }));
    check(ov390.doc <= ov390.vw && ov390.body <= ov390.vw, `horizontal overflow at 390px: ${JSON.stringify(ov390)}`);
    await assertNoAxeIssues(page, "390px mobile");

    await ctx.close();

    // =========================================================================
    // Part B: tool-paint Product.material parity against CLI `bim catalog use`
    // =========================================================================
    const pctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 });
    const ppage = await pctx.newPage();
    ppage.on("pageerror", (e) => errors.push(`paint pageerror: ${e.message}`));
    ppage.on("console", (m) => {
      if (m.type() === "error") errors.push(`paint console.error: ${m.text()}`);
    });
    await ppage.goto(`${staticSrv.url}?sync=ws://127.0.0.1:${syncPaint.port}`, { waitUntil: "networkidle" });
    await ppage.waitForSelector('[data-testid="viewport-3d"]', { timeout: 25000 });
    await ppage.waitForFunction(() => {
      const el = document.querySelector('[data-testid="status-bar"]');
      return el && /webgpu|webgl2/i.test(el.textContent || "");
    }, { timeout: 25000 });
    await sleep(600);

    // Import catalog & select oakridge:BRK-RED
    await ppage.locator('[data-testid="tab-catalogues"]').click();
    await ppage.locator('[data-testid="catalog-import"]').setInputFiles(catFile);
    const prodBtn = ppage.locator('[data-testid="product-oakridge:BRK-RED"]');
    check(await until(async () => (await prodBtn.count()) === 1, 8000), "product-oakridge:BRK-RED not listed after import");
    await prodBtn.click();

    // Zoom extents & paint the box center face in viewport-3d
    await ppage.keyboard.press("Shift+Z");
    await sleep(250);
    await ppage.locator('[data-testid="tool-paint"]').click();
    const vb = await ppage.locator('[data-testid="viewport-3d"]').boundingBox();
    await ppage.mouse.click(vb.x + vb.width * 0.5, vb.y + vb.height * 0.5);

    // Wait for Product + Material to sync to server and verify exact parity with `bim catalog use`
    const synced = await until(() => {
      syncPeerSnapshot(peerPaint, syncPaint.port);
      try {
        const prod = showEntity(peerPaint, "oakridge:BRK-RED");
        const mat = showEntity(peerPaint, "oakridge:BRK-RED:mat");
        return { prod: stripInternal(prod.props), mat: stripInternal(mat.props) };
      } catch {
        return null;
      }
    }, 10000, 300);

    check(synced, "tool-paint did not create Product oakridge:BRK-RED and Material oakridge:BRK-RED:mat");
    check(
      synced.prod.material && synced.prod.material.ref === "oakridge:BRK-RED:mat",
      `Product.material mismatch: got ${JSON.stringify(synced.prod.material)}, want {ref:"oakridge:BRK-RED:mat"}`,
    );
    check(
      JSON.stringify(synced.prod) === JSON.stringify(wantProd),
      `Product props differ from bim catalog use:\n  got:  ${JSON.stringify(synced.prod)}\n  want: ${JSON.stringify(wantProd)}`,
    );
    check(
      JSON.stringify(synced.mat) === JSON.stringify(wantMat),
      `Material props differ from bim catalog use:\n  got:  ${JSON.stringify(synced.mat)}\n  want: ${JSON.stringify(wantMat)}`,
    );

    await pctx.close();
    check(errors.length === 0, `console/page errors detected: ${errors.slice(0, 5).join(" | ")}`);
    console.log("T19.2 judge: all checks passed");
  } finally {
    await browser.close().catch(() => {});
    syncMain.proc.kill();
    syncPaint.proc.kill();
    staticSrv.server.close();
  }
}

main().catch((e) => fail(e && e.stack ? e.stack : String(e)));
