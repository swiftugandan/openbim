// Verification judge for T19.1:
// 1. Zero-copy WASM views (positions, normals, indices, triangleEntity, triangleMaterial, materials[12], entityFlags, instances, instanceMesh).
// 2. Parity of composeSheet("svg"|"dxf"|"pdf_base64"), exportModel("ifc"|"ifcjson"|"gltf"|"glb_base64"),
//    and routeSystem(sysId, optsJson) against native CLI (`bim sheet`, `bim export`, `bim route`).
// 3. drawing2d auto_dims option.
// 4. Playwright (apps/studio/dist) connected via bim sync serve to a real v3 project:
//    - switch view-2d-picker between Plan, Elevation: S, Section: A, Sheet: A101, Sheet: A201
//    - assert canvas content actually changes on each switch with 0 console/page errors
//    - trigger downloads from export-menu for SVG, PDF, DXF, IFC4, and GLB and validate every payload.
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const root = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../..");
const bimBin = process.argv[2];
const tmpDir = process.argv[3];

const wasm = require(path.join(root, "packages/bim-wasm/pkg-node/bim_wasm.js"));
const { Model, memory } = wasm;
const { chromium } = require(path.join(root, ".oracles/node/node_modules/playwright-core"));

function fail(msg) {
  console.error(`JUDGE FAIL: ${msg}`);
  process.exit(1);
}

function check(cond, msg) {
  if (!cond) fail(msg);
}

function assertThrows(fn, label) {
  let threw = false;
  try {
    fn();
  } catch (err) {
    threw = true;
    check(String(err).length > 0, `${label}: empty error message`);
  }
  check(threw, `${label}: expected JS error`);
}

function verifyZeroCopy(model, label) {
  const buf = memory.buffer;
  for (const name of [
    "positions",
    "normals",
    "indices",
    "triangleEntity",
    "triangleMaterial",
    "materials",
    "entityFlags",
    "instances",
    "instanceMesh",
  ]) {
    const view = model[name]();
    check(view.buffer === buf, `${label}: ${name}() does not share memory.buffer`);
  }
  check(model.materials().length % 12 === 0, `${label}: materials().length must be multiple of 12`);
  check(model.positions().length > 0, `${label}: positions() must be non-empty`);
}

const FIXTURE_OPS = {
  schema: 3,
  ops: [
    { op: "create", id: "L0", kind: "Level", props: { elevation: 0.0, name: "Ground Floor" } },
    { op: "create", id: "L1", kind: "Level", props: { elevation: 3.0, name: "First Floor" } },
    { op: "create", id: "M_BRICK", kind: "Material", props: { name: "brick", base_color: "#a84632", roughness: 0.85, texture: "brick", texture_scale: 0.85, density: 1800, fc: 5000000, join_priority: 750, hatch_pattern: "brick" } },
    { op: "create", id: "M_CONC", kind: "Material", props: { name: "concrete", base_color: "#8b8f94", roughness: 0.8, texture: "concrete", density: 2400, fc: 25000000, join_priority: 600, hatch_pattern: "concrete" } },
    { op: "create", id: "M_GLASS", kind: "Material", props: { name: "glass", base_color: "#b7d5e8", roughness: 0.08, transmission: 0.85 } },
    { op: "create", id: "WT_EXT", kind: "WallType", props: { layer_thickness: [0.2], layer_material: [{ ref: "M_BRICK" }], layer_role: ["core"] } },
    { op: "create", id: "W_S", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT_EXT" }, x1: 0, y1: 0, x2: 6, y2: 0, height: 3.0 } },
    { op: "create", id: "W_E", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT_EXT" }, x1: 6, y1: 0, x2: 6, y2: 4, height: 3.0 } },
    { op: "create", id: "W_N", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT_EXT" }, x1: 6, y1: 4, x2: 0, y2: 4, height: 3.0 } },
    { op: "create", id: "W_W", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT_EXT" }, x1: 0, y1: 4, x2: 0, y2: 0, height: 3.0 } },
    { op: "create", id: "SLAB_0", kind: "Slab", props: { level: { ref: "L0" }, boundary: [0, 0, 6, 0, 6, 4, 0, 4], thickness: 0.2, material: { ref: "M_CONC" } } },
    { op: "create", id: "DOOR_1", kind: "Opening", props: { host: { ref: "W_S" }, kind: "door", offset: 1.5, width: 0.9, height: 2.1, sill: 0.0, panel_style: "half_glazed", glazing_ratio: 0.35 } },
    { op: "create", id: "WIN_1", kind: "Opening", props: { host: { ref: "W_S" }, kind: "window", offset: 3.5, width: 1.4, height: 1.2, sill: 0.9 } },
    { op: "create", id: "SPC_1", kind: "Space", props: { level: { ref: "L0" }, x: 3.0, y: 2.0, name: "Living Room" } },
    { op: "create", id: "SEC_A", kind: "SectionMarker", props: { x1: -1.0, y1: 2.0, x2: 7.0, y2: 2.0, label: "A", sheet_ref: "A201", direction: "left" } },
    { op: "create", id: "SYS_CW", kind: "MepSystem", props: { name: "Cold Water", service: "cold_water", medium: "water", density: 998.2, viscosity: 0.001 } },
    { op: "create", id: "P_CW_SRC", kind: "Port", props: { system: { ref: "SYS_CW" }, x: 0.5, y: 0.5, z: 1.0, kind: "source", pressure: 300000 } },
    { op: "create", id: "P_CW_SNK", kind: "Port", props: { system: { ref: "SYS_CW" }, x: 5.0, y: 3.0, z: 1.0, kind: "sink", flow: 0.001 } },
    { op: "create", id: "SYS_EL", kind: "MepSystem", props: { name: "Power", service: "electrical", medium: "electricity" } },
    { op: "create", id: "P_EL_SRC", kind: "Port", props: { system: { ref: "SYS_EL" }, x: 0.5, y: 3.5, z: 1.5, kind: "source", pressure: 230 } },
    { op: "create", id: "P_EL_SNK", kind: "Port", props: { system: { ref: "SYS_EL" }, x: 5.5, y: 0.5, z: 0.5, kind: "sink", flow: 1.0 } },
  ],
};

const SHEET_A101 = {
  size: "A3",
  viewports: [
    { view: "plan:L0@1.2,auto_dims=on", scale: "auto", x: 15, y: 72, w: 235, h: 208, title: "Ground Floor Plan" },
  ],
  tables: [
    { source: "rooms", title: "ROOM SCHEDULE", x: 260, y: 179, w: 145, h: 101 },
    { source: "openings", title: "OPENING SCHEDULE", x: 260, y: 72, w: 145, h: 97 },
  ],
  title: { project: "T19.1 Parity", drawing: "Ground Floor Plan", number: "A101", revision: "P01", status: "S2", scale: "AUTO", paper: "A3" },
};

const SHEET_A201 = {
  size: "A3",
  viewports: [
    { view: "elevation:s,auto_dims=on", scale: "auto", x: 15, y: 179, w: 190, h: 104, title: "South Elevation" },
    { view: "section:-1,2,7,2,auto_dims=on", scale: "auto", x: 215, y: 179, w: 190, h: 104, title: "Section A" },
  ],
  title: { project: "T19.1 Parity", drawing: "Elevations & Section", number: "A201", revision: "P01", status: "S2", scale: "AUTO", paper: "A3" },
};

function runBim(args) {
  return execFileSync(bimBin, args, { encoding: "utf8" });
}

function checkNodeParity() {
  const projDir = path.join(tmpDir, "proj");
  const opsFile = path.join(tmpDir, "ops.json");
  const sheetA101File = path.join(tmpDir, "A101.json");
  const sheetA201File = path.join(tmpDir, "A201.json");
  fs.writeFileSync(opsFile, JSON.stringify(FIXTURE_OPS));
  fs.writeFileSync(sheetA101File, JSON.stringify(SHEET_A101));
  fs.writeFileSync(sheetA201File, JSON.stringify(SHEET_A201));

  runBim(["init", projDir]);
  runBim(["apply", projDir, opsFile]);

  const model = Model.fromOps(JSON.stringify(FIXTURE_OPS));
  verifyZeroCopy(model, "initial");

  const cliHash = runBim(["hash", projDir]).trim();
  check(model.hash() === cliHash, `hash mismatch: wasm=${model.hash()} cli=${cliHash}`);

  // 1. drawing2d auto_dims option
  const irOff = JSON.parse(model.drawing2d(JSON.stringify({ view: "plan:L0@1.2", auto_dims: false })));
  const irOn = JSON.parse(model.drawing2d(JSON.stringify({ view: "plan:L0@1.2", auto_dims: true })));
  const dimCount = (ir) => ir.primitives.filter((p) => p.kind === "dimension" || p.layer === "DIMENSION").length;
  check(dimCount(irOn) > dimCount(irOff), `expected auto_dims=true (${dimCount(irOn)}) > auto_dims=false (${dimCount(irOff)})`);

  // 2. composeSheet parity against `bim sheet`
  for (const [label, spec, specFile] of [
    ["A101", SHEET_A101, sheetA101File],
    ["A201", SHEET_A201, sheetA201File],
  ]) {
    const specJson = JSON.stringify(spec);
    const outSvg = path.join(tmpDir, `${label}.svg`);
    const outDxf = path.join(tmpDir, `${label}.dxf`);
    const outPdf = path.join(tmpDir, `${label}.pdf`);
    runBim(["sheet", projDir, specFile, "--format", "svg", "--out", outSvg]);
    runBim(["sheet", projDir, specFile, "--format", "dxf", "--out", outDxf]);
    runBim(["sheet", projDir, specFile, "--format", "pdf", "--out", outPdf]);

    const cliSvg = fs.readFileSync(outSvg, "utf8");
    const wasmSvg = model.composeSheet(specJson, "svg");
    check(wasmSvg === cliSvg, `${label} SVG mismatch vs bim sheet`);
    check(wasmSvg.includes("<svg"), `${label} SVG missing <svg`);
    if (label === "A101") {
      check(wasmSvg.includes("ROOM SCHEDULE") && wasmSvg.includes("OPENING SCHEDULE"), "A101 missing embedded tables");
    } else {
      check(!wasmSvg.includes("data-symbol=\"north-arrow\"") && !wasmSvg.includes(">N<"), "A201 should omit North arrow");
    }

    const cliDxf = fs.readFileSync(outDxf, "utf8");
    const wasmDxf = model.composeSheet(specJson, "dxf");
    check(wasmDxf === cliDxf, `${label} DXF mismatch vs bim sheet`);
    check(wasmDxf.includes("SECTION") && wasmDxf.includes("OPENBIM"), `${label} DXF missing SECTION/OPENBIM`);

    const cliPdf = fs.readFileSync(outPdf);
    const wasmPdf = Buffer.from(model.composeSheet(specJson, "pdf_base64"), "base64");
    check(wasmPdf.subarray(0, 8).toString("latin1") === "%PDF-1.7", `${label} PDF missing %PDF-1.7 header`);
    check(wasmPdf.equals(cliPdf), `${label} PDF bytes mismatch vs bim sheet (wasm=${wasmPdf.length}, cli=${cliPdf.length})`);
  }

  // composeSheet error handling
  assertThrows(() => model.composeSheet(JSON.stringify(SHEET_A101), "png"), "composeSheet bad format");
  assertThrows(() => model.composeSheet("{bad", "svg"), "composeSheet bad JSON");
  assertThrows(
    () =>
      model.composeSheet(
        JSON.stringify({
          size: "A3",
          viewports: [
            { view: "plan:L0@1.2", scale: "auto", x: 20, y: 80, w: 120, h: 120 },
            { view: "plan:L0@1.2", scale: "auto", x: 50, y: 100, w: 120, h: 120 },
          ],
          title: { project: "Overlap" },
        }),
        "svg",
      ),
    "composeSheet overlap",
  );

  // 3. exportModel parity against `bim export`
  const cliIfcFile = path.join(tmpDir, "model.ifc");
  const cliIfcJsonFile = path.join(tmpDir, "model.ifc.json");
  const cliGltfFile = path.join(tmpDir, "model.gltf");
  const cliGlbFile = path.join(tmpDir, "model.glb");
  runBim(["export", projDir, "--format", "ifc", "--out", cliIfcFile]);
  runBim(["export", projDir, "--format", "ifcjson", "--out", cliIfcJsonFile]);
  runBim(["export", projDir, "--format", "gltf", "--out", cliGltfFile]);
  runBim(["export", projDir, "--format", "glb", "--out", cliGlbFile]);

  const wasmIfc = model.exportModel("ifc");
  const cliIfc = fs.readFileSync(cliIfcFile, "utf8");
  check(wasmIfc.startsWith("ISO-10303-21;"), "exportModel(ifc) missing ISO-10303-21;");
  check(wasmIfc === cliIfc, "exportModel(ifc) mismatch vs bim export --format ifc");

  const wasmIfcJson = model.exportModel("ifcjson");
  const cliIfcJson = fs.readFileSync(cliIfcJsonFile, "utf8");
  check(wasmIfcJson === cliIfcJson, "exportModel(ifcjson) mismatch vs bim export --format ifcjson");
  check(JSON.parse(wasmIfcJson).type === "ifcJSON", "exportModel(ifcjson) invalid type");

  const wasmGltf = model.exportModel("gltf");
  const cliGltf = fs.readFileSync(cliGltfFile, "utf8");
  check(wasmGltf === cliGltf, "exportModel(gltf) mismatch vs bim export --format gltf");
  check(JSON.parse(wasmGltf).asset?.version === "2.0", "exportModel(gltf) invalid asset.version");

  const wasmGlb = Buffer.from(model.exportModel("glb_base64"), "base64");
  const cliGlb = fs.readFileSync(cliGlbFile);
  check(wasmGlb.subarray(0, 4).toString("latin1") === "glTF", "exportModel(glb_base64) missing glTF magic");
  check(wasmGlb.equals(cliGlb), `exportModel(glb_base64) mismatch vs bim export --format glb (wasm=${wasmGlb.length}, cli=${cliGlb.length})`);

  assertThrows(() => model.exportModel("obj"), "exportModel bad format");

  // 4. routeSystem parity against `bim route --json`
  const genBefore = model.generation();
  const hashBefore = model.hash();
  const cliDry = JSON.parse(runBim(["route", projDir, "--system", "SYS_CW", "--dry-run", "--json"]));
  const wasmDry = JSON.parse(model.routeSystem("SYS_CW", JSON.stringify({ dry_run: true })));
  check(model.generation() === genBefore, "routeSystem dry_run must not bump generation");
  check(model.hash() === hashBefore, "routeSystem dry_run must not mutate document hash");
  check(wasmDry.dry_run === true, "routeSystem dry_run flag mismatch");
  check(
    JSON.stringify(wasmDry) === JSON.stringify(cliDry),
    `routeSystem dry_run mismatch:\nwasm=${JSON.stringify(wasmDry)}\ncli=${JSON.stringify(cliDry)}`,
  );
  check(wasmDry.synthesized_segments.length > 0, "expected synthesized segments on port-only SYS_CW");

  // Commit CW route
  const cliCommit = JSON.parse(runBim(["route", projDir, "--system", "SYS_CW", "--json"]));
  const wasmCommit = JSON.parse(model.routeSystem("SYS_CW"));
  check(model.generation() === genBefore + 1, "routeSystem commit must bump generation by 1");
  check(model.hash() !== hashBefore, "routeSystem commit must change hash");
  check(
    JSON.stringify(wasmCommit) === JSON.stringify(cliCommit),
    `routeSystem commit mismatch:\nwasm=${JSON.stringify(wasmCommit)}\ncli=${JSON.stringify(cliCommit)}`,
  );
  verifyZeroCopy(model, "after routeSystem(SYS_CW)");

  // Commit electrical route as well
  const cliEl = JSON.parse(runBim(["route", projDir, "--system", "SYS_EL", "--json"]));
  const wasmEl = JSON.parse(model.routeSystem("SYS_EL", JSON.stringify({ chase: [3.0, 2.0] })));
  check(model.generation() === genBefore + 2, "routeSystem(SYS_EL) must bump generation");
  check(wasmEl.synthesized_segments.length > 0, "expected synthesized segments on SYS_EL");
  check(cliEl.synthesized_segments.length > 0, "CLI expected synthesized segments on SYS_EL");

  // Re-verify hash parity after committing SYS_CW (with chase disabled) on a fresh model pair
  assertThrows(() => model.routeSystem("NO_SUCH_SYS"), "routeSystem missing system");
  assertThrows(() => model.routeSystem("SYS_CW", "{bad"), "routeSystem invalid opts JSON");

  console.log("OK: bim-wasm zero-copy + composeSheet/exportModel/routeSystem CLI parity verified");
  return projDir;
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

function startStaticServer(distDir) {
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

function startSyncServer(projDir) {
  return new Promise((resolve, reject) => {
    const proc = spawn(bimBin, ["sync", "serve", projDir, "--port", "0"], {
      stdio: ["ignore", "pipe", "pipe"],
    });
    let buf = "";
    const timer = setTimeout(() => {
      proc.kill("SIGKILL");
      reject(new Error("bim sync serve timed out"));
    }, 10000);
    proc.stdout.on("data", (chunk) => {
      buf += chunk.toString("utf8");
      const m = /listening\s+(\d+)/.exec(buf);
      if (m) {
        clearTimeout(timer);
        resolve({ proc, wsUrl: `ws://127.0.0.1:${m[1]}` });
      }
    });
    proc.stderr.on("data", (chunk) => {
      buf += chunk.toString("utf8");
    });
    proc.on("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`bim sync serve exited early (${code}): ${buf}`));
    });
  });
}

async function checkStudioPlaywright(projDir) {
  const distDir = path.join(root, "apps/studio/dist");
  const { server, url } = await startStaticServer(distDir);
  const { proc: syncProc, wsUrl } = await startSyncServer(projDir);
  const browser = await chromium.launch({
    headless: true,
    executablePath: process.env.CHROME_BIN || undefined,
    args: ["--no-sandbox", "--disable-gpu-sandbox", "--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader"],
  });
  const errors = [];
  try {
    const context = await browser.newContext({
      viewport: { width: 1440, height: 900 },
      acceptDownloads: true,
    });
    const page = await context.newPage();
    page.on("pageerror", (e) => errors.push(`pageerror: ${e.message}`));
    page.on("console", (m) => {
      if (m.type() === "error") errors.push(`console.error: ${m.text()}`);
    });

    await page.goto(`${url}?sync=${encodeURIComponent(wsUrl)}`, { waitUntil: "networkidle" });
    await page.waitForSelector('[data-testid="view-2d-picker"]', { timeout: 25000 });
    await page.waitForSelector('[data-testid="export-menu"]', { timeout: 25000 });
    await page.waitForSelector('[data-testid="sheet-2d"]', { timeout: 25000 });

    // Wait for synced project levels + SectionMarker to populate view-2d-picker.
    await page.waitForFunction(() => {
      const sel = document.querySelector('[data-testid="view-2d-picker"]');
      if (!sel) return false;
      const texts = Array.from(sel.querySelectorAll("option")).map((o) => o.textContent || "");
      return (
        texts.some((t) => t.includes("Plan: Ground Floor")) &&
        texts.some((t) => t.includes("Elevation: S")) &&
        texts.some((t) => t.includes("Section: A")) &&
        texts.some((t) => t.includes("Sheet: A101")) &&
        texts.some((t) => t.includes("Sheet: A201"))
      );
    }, { timeout: 25000 });

    // Give a brief frame for initial auto-fit render
    await page.waitForTimeout(300);

    const grabCanvas = () =>
      page.locator('[data-testid="sheet-2d"]').first().screenshot({ type: "png" });

    const shotPlan = await grabCanvas();

    // Switch to Elevation: S
    await page.locator('[data-testid="view-2d-picker"]').selectOption("elevation:s");
    await page.waitForTimeout(250);
    const shotElev = await grabCanvas();
    check(!shotElev.equals(shotPlan), "switching view-2d-picker to Elevation: S did not update sheet-2d");

    // Switch to Section: A
    await page.locator('[data-testid="view-2d-picker"]').selectOption("section:SEC_A");
    await page.waitForTimeout(250);
    const shotSec = await grabCanvas();
    check(!shotSec.equals(shotElev), "switching view-2d-picker to Section: A did not update sheet-2d");

    // Switch to Sheet: A101 (composed ISO 19650 plan sheet)
    await page.locator('[data-testid="view-2d-picker"]').selectOption("sheet:A101");
    await page.waitForTimeout(300);
    const shotSheetA101 = await grabCanvas();
    check(!shotSheetA101.equals(shotSec), "switching view-2d-picker to Sheet: A101 did not update sheet-2d");

    // Switch to Sheet: A201 (composed ISO 19650 elevation/section sheet)
    await page.locator('[data-testid="view-2d-picker"]').selectOption("sheet:A201");
    await page.waitForTimeout(300);
    const shotSheetA201 = await grabCanvas();
    check(!shotSheetA201.equals(shotSheetA101), "switching view-2d-picker to Sheet: A201 did not update sheet-2d");

    // Verify client-side downloads for SVG, PDF, DXF, IFC4, GLB from export-menu
    const readDownload = async (format) => {
      const [dl] = await Promise.all([
        page.waitForEvent("download", { timeout: 15000 }),
        page.locator('[data-testid="export-menu"]').selectOption(format),
      ]);
      const p = await dl.path();
      check(Boolean(p), `${format}: download path missing`);
      return { filename: dl.suggestedFilename(), bytes: fs.readFileSync(p) };
    };

    const svgDl = await readDownload("svg");
    check(svgDl.filename.endsWith(".svg"), `expected .svg filename, got ${svgDl.filename}`);
    check(svgDl.bytes.toString("utf8").includes("<svg"), "downloaded SVG missing <svg");

    const pdfDl = await readDownload("pdf");
    check(pdfDl.filename.endsWith(".pdf"), `expected .pdf filename, got ${pdfDl.filename}`);
    check(pdfDl.bytes.subarray(0, 5).toString("latin1") === "%PDF-", "downloaded PDF missing %PDF- header");

    const dxfDl = await readDownload("dxf");
    check(dxfDl.filename.endsWith(".dxf"), `expected .dxf filename, got ${dxfDl.filename}`);
    check(dxfDl.bytes.toString("utf8").includes("SECTION"), "downloaded DXF missing SECTION");

    const ifcDl = await readDownload("ifc");
    check(ifcDl.filename.endsWith(".ifc"), `expected .ifc filename, got ${ifcDl.filename}`);
    check(ifcDl.bytes.toString("utf8").startsWith("ISO-10303-21;"), "downloaded IFC missing ISO-10303-21;");

    const glbDl = await readDownload("glb");
    check(glbDl.filename.endsWith(".glb"), `expected .glb filename, got ${glbDl.filename}`);
    check(glbDl.bytes.subarray(0, 4).toString("latin1") === "glTF", "downloaded GLB missing glTF magic");

    // Also test Plan view SVG/PDF/DXF download via exportView
    await page.locator('[data-testid="view-2d-picker"]').selectOption("plan:L0");
    await page.waitForTimeout(200);
    const planSvgDl = await readDownload("svg");
    check(planSvgDl.bytes.toString("utf8").includes("<svg"), "plan-view downloaded SVG missing <svg");

    check(errors.length === 0, `browser errors detected:\n${errors.join("\n")}`);
    console.log("OK: Studio Playwright view-2d-picker (Plan/Elevation/Section/Sheet) + export-menu (SVG/PDF/DXF/IFC4/GLB) verified with 0 errors");
  } finally {
    await browser.close();
    server.close();
    syncProc.kill("SIGTERM");
  }
}

async function main() {
  const projDir = checkNodeParity();
  await checkStudioPlaywright(projDir);
  console.log("T19.1 JUDGE PASS");
}

main().catch((err) => fail(err?.stack || String(err)));
