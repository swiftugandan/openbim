// T29.1 Playwright judge: serve packages/bim-wasm WITHOUT COOP/COEP headers, assert
// crossOriginIsolated === false, run heavy composeSheet / routeSystem("all") / solve / exportModel /
// importIfc / validate / applySketchBatch / spatialQuery calls through ComputeWorkerClient, verify
// transferable ArrayBuffer results, cancellation, and non-blocking main-thread responsiveness.
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";

const [rootDir] = process.argv.slice(2);
const require = createRequire(import.meta.url);
const { chromium } = require(path.join(rootDir, ".oracles/node/node_modules/playwright-core"));

const fail = (msg) => { console.error(`JUDGE FAIL: ${msg}`); process.exit(1); };
setTimeout(() => fail("Playwright judge timed out after 90 s"), 90_000).unref();

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".wasm": "application/wasm",
  ".json": "application/json; charset=utf-8",
  ".css": "text/css; charset=utf-8",
};

const htmlPage = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>T29.1 Worker Test</title></head>
<body><main>ok</main></body></html>`;

const server = http.createServer((req, res) => {
  const urlPath = (req.url || "/").split("?")[0];
  // Intentionally NO Cross-Origin-Opener-Policy and NO Cross-Origin-Embedder-Policy headers!
  if (urlPath === "/" || urlPath === "/index.html") {
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    res.end(htmlPage);
    return;
  }
  if (urlPath === "/favicon.ico") {
    res.writeHead(204);
    res.end();
    return;
  }
  const safe = path.normalize(urlPath).replace(/^(\.\.[/\\])+/, "");
  const full = path.join(rootDir, safe);
  if (!full.startsWith(rootDir) || !fs.existsSync(full) || fs.statSync(full).isDirectory()) {
    res.writeHead(404);
    res.end(`not found: ${urlPath}`);
    return;
  }
  const ext = path.extname(full);
  res.writeHead(200, { "content-type": MIME[ext] || "application/octet-stream" });
  fs.createReadStream(full).pipe(res);
});

await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const { port } = server.address();
const baseUrl = `http://127.0.0.1:${port}`;

function findChrome() {
  const candidates = [
    process.env.CHROME_BIN,
    "/usr/bin/google-chrome-stable",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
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
    args: ["--no-sandbox", "--disable-dev-shm-usage"],
  });
  const context = await browser.newContext();
  const page = await context.newPage();

  const errors = [];
  page.on("pageerror", (err) => errors.push(`pageerror: ${err.message}`));
  page.on("console", (msg) => {
    if (msg.type() === "error") errors.push(`console.error: ${msg.text()}`);
  });

  await page.goto(baseUrl, { waitUntil: "domcontentloaded" });

  const report = await page.evaluate(async () => {
    const { ComputeWorkerClient } = await import("/packages/bim-wasm/dist/index.js");

    const crossOriginIsolated = globalThis.crossOriginIsolated;
    if (crossOriginIsolated !== false) {
      throw new Error(`Expected crossOriginIsolated === false, got ${crossOriginIsolated}`);
    }

    // Build a substantial multi-story model so composeSheet and routeSystem("all") do real work.
    const ops = [
      { op: "create", id: "L0", kind: "Level", props: { elevation: 0, name: "Ground" } },
      { op: "create", id: "L1", kind: "Level", props: { elevation: 3, name: "First" } },
      { op: "create", id: "L2", kind: "Level", props: { elevation: 6, name: "Roof" } },
      { op: "create", id: "MC", kind: "Material", props: { name: "concrete", base_color: "#99a0a8", conductivity: 1.7, density: 2400, embodied_carbon: 0.14, cost_rate: 160 } },
      { op: "create", id: "WT", kind: "WallType", props: { layer_thickness: [0.2], layer_material: [{ ref: "MC" }], layer_role: ["core"] } },
      { op: "create", id: "SITE", kind: "Site", props: { name: "WorkerSite", latitude: 47.4, longitude: 8.5, ground_elevation: 0 } },
      { op: "create", id: "T1", kind: "ScheduleTask", props: { wbs: "1.1", name: "Core", duration_days: 7, start_day: 0 } },
      { op: "create", id: "T2", kind: "ScheduleTask", props: { wbs: "1.2", name: "MEP", duration_days: 5, start_day: 7, predecessors: [{ ref: "T1" }] } },
    ];
    for (const [lvl, z] of [["L0", 0], ["L1", 3]]) {
      ops.push(
        { op: "create", id: `W_${lvl}_S`, kind: "Wall", props: { level: { ref: lvl }, x1: 0, y1: 0, x2: 12, y2: 0, height: 3, type: { ref: "WT" } } },
        { op: "create", id: `W_${lvl}_E`, kind: "Wall", props: { level: { ref: lvl }, x1: 12, y1: 0, x2: 12, y2: 8, height: 3, type: { ref: "WT" } } },
        { op: "create", id: `W_${lvl}_N`, kind: "Wall", props: { level: { ref: lvl }, x1: 12, y1: 8, x2: 0, y2: 8, height: 3, type: { ref: "WT" } } },
        { op: "create", id: `W_${lvl}_W`, kind: "Wall", props: { level: { ref: lvl }, x1: 0, y1: 8, x2: 0, y2: 0, height: 3, type: { ref: "WT" } } },
        { op: "create", id: `D_${lvl}`, kind: "Opening", props: { host: { ref: `W_${lvl}_S` }, kind: "door", offset: 5, sill: 0, width: 1.0, height: 2.1 } },
        { op: "create", id: `SP_${lvl}`, kind: "Space", props: { level: { ref: lvl }, x: 6, y: 4, name: `Zone_${lvl}`, use: "office" } },
        { op: "create", id: `SL_${lvl}`, kind: "Slab", props: { level: { ref: lvl === "L0" ? "L1" : "L2" }, boundary: [0, 0, 12, 0, 12, 8, 0, 8], thickness: 0.2 } },
      );
      for (let i = 0; i < 4; i++) {
        ops.push({ op: "create", id: `WIN_${lvl}_${i}`, kind: "Opening", props: { host: { ref: `W_${lvl}_N` }, kind: "window", offset: 1.5 + i * 2.5, sill: 0.9, width: 1.2, height: 1.4 } });
      }
      for (let x = 2; x <= 10; x += 4) {
        ops.push({ op: "create", id: `COL_${lvl}_${x}`, kind: "Column", props: { x, y: 4, base: { ref: lvl }, top: { ref: lvl === "L0" ? "L1" : "L2" }, section_b: 0.3, section_h: 0.3, material: { ref: "MC" } } });
      }
    }
    ops.push(
      { op: "create", id: "SYS_CW", kind: "MepSystem", props: { name: "CW", service: "cold_water", medium: "water", density: 998.2, viscosity: 0.001 } },
      { op: "create", id: "P1", kind: "Port", props: { system: { ref: "SYS_CW" }, x: 1, y: 1.5, z: 2.6, kind: "source", pressure: 350000 } },
      { op: "create", id: "P2", kind: "Port", props: { system: { ref: "SYS_CW" }, x: 10.5, y: 1.5, z: 2.6, kind: "sink", flow: 0.001 } },
      { op: "create", id: "P3", kind: "Port", props: { system: { ref: "SYS_CW" }, x: 10.5, y: 6.5, z: 5.6, kind: "sink", flow: 0.001 } },
      { op: "create", id: "SYS_HW", kind: "MepSystem", props: { name: "HW", service: "hot_water", medium: "water", density: 983.2, viscosity: 0.0005 } },
      { op: "create", id: "P4", kind: "Port", props: { system: { ref: "SYS_HW" }, x: 1, y: 6.5, z: 2.6, kind: "source", pressure: 350000 } },
      { op: "create", id: "P5", kind: "Port", props: { system: { ref: "SYS_HW" }, x: 10.5, y: 6.5, z: 2.6, kind: "sink", flow: 0.001 } },
    );
    const snapshotOps = JSON.stringify({ schema: 4, ops });

    const client = new ComputeWorkerClient("/packages/bim-wasm/dist/worker.js");
    const initRes = await client.init(snapshotOps);

    // Measure main-thread responsiveness with timer ticks during heavy worker calls.
    let timerTicks = 0;
    let maxGapMs = 0;
    let lastTick = performance.now();
    const timer = setInterval(() => {
      const now = performance.now();
      const gap = now - lastTick;
      if (gap > maxGapMs) maxGapMs = gap;
      lastTick = now;
      timerTicks++;
    }, 10);

    const sheetSpec = JSON.stringify({
      sheets: [
        { size: "A3", viewports: [{ view: "plan:L0@1.2,auto_dims=on", scale: "auto", x: 15, y: 120, w: 180, h: 140 }], title: { project: "Worker", number: "A101", scale: "AUTO" } },
        { size: "A3", viewports: [{ view: "plan:L1@1.2,auto_dims=on", scale: "auto", x: 15, y: 120, w: 180, h: 140 }], title: { project: "Worker", number: "A102", scale: "AUTO" } },
        { size: "A3", viewports: [{ view: "elevation:s,auto_dims=on", scale: "auto", x: 15, y: 120, w: 180, h: 140 }], title: { project: "Worker", number: "A201", scale: "AUTO" } },
      ],
    });

    const t0 = performance.now();
    const pdfRes = await client.composeSheet(sheetSpec, "pdf");
    const routeRes = await client.routeSystem("all");
    const energyRes = await client.solve("energy");
    const carbonRes = await client.solve("carbon");
    const costRes = await client.solve("cost_schedule");
    const gbxmlRes = await client.exportModel("gbxml");
    const ifcRes = await client.exportModel("IFC4X3_ADD2");
    const glbRes = await client.exportModel("glb");
    const valRes = await client.validate("ibc");
    const sqRes = await client.spatialQuery(JSON.stringify({ kind: "nearest", point: [2, 4, 1.5], k: 1 }));
    const sketchRes = await client.applySketchBatch(
      JSON.stringify({ schema: 4, commands: [{ op: "line", shape: "SH_TEST", from: [0, 0, 0], to: [2, 0, 0] }] }),
      { dryRun: true },
    );
    const totalMs = performance.now() - t0;
    clearInterval(timer);

    // Import the exported IFC4X3_ADD2 bytes back on a clean snapshot.
    const impRes = await client.importIfc(ifcRes.buffer, { format: "ifc", snapshotOps: JSON.stringify({ schema: 4, ops: [] }) });

    // Cancellation test
    const ac = new AbortController();
    const cancelPromise = client.composeSheet(sheetSpec, "pdf", { snapshotOps, signal: ac.signal });
    ac.abort("user cancel");
    let abortedName = "";
    try {
      await cancelPromise;
    } catch (e) {
      abortedName = e && e.name ? e.name : "unknown";
    }

    client.terminate();

    const dec = new TextDecoder();
    const pdfHead = dec.decode(new Uint8Array(pdfRes.buffer, 0, 8));
    const glbHead = dec.decode(new Uint8Array(glbRes.buffer, 0, 4));
    const gbxmlStr = dec.decode(gbxmlRes.buffer);
    const ifcStr = dec.decode(ifcRes.buffer);
    const impJson = JSON.parse(dec.decode(impRes.buffer));
    const sqJson = JSON.parse(dec.decode(sqRes.buffer));
    const routeJson = JSON.parse(dec.decode(routeRes.buffer));

    return {
      crossOriginIsolated,
      initHash: initRes.hash,
      timerTicks,
      maxGapMs,
      totalMs,
      allArrayBuffers: [
        pdfRes.buffer,
        routeRes.buffer,
        energyRes.buffer,
        carbonRes.buffer,
        costRes.buffer,
        gbxmlRes.buffer,
        ifcRes.buffer,
        glbRes.buffer,
        valRes.buffer,
        sqRes.buffer,
        sketchRes.buffer,
        impRes.buffer,
      ].every((b) => b instanceof ArrayBuffer && b.byteLength > 0),
      pdfBytes: pdfRes.buffer.byteLength,
      pdfHead,
      glbHead,
      hasGbxml: gbxmlStr.includes("<gbXML") && gbxmlStr.includes("</gbXML>"),
      hasIfc4x3: ifcStr.includes("FILE_SCHEMA(('IFC4X3_ADD2'));"),
      hasRouteOps: typeof routeRes.opsJson === "string" && routeRes.opsJson.length > 0,
      hasRouteSystems: Array.isArray(routeJson.systems) && routeJson.systems.length === 2,
      impCount: impJson.count,
      nearestHit: sqJson.hits?.[0]?.entity,
      hasSketchOps: typeof sketchRes.opsJson === "string" && sketchRes.opsJson.length > 0,
      abortedName,
    };
  });

  if (errors.length > 0) fail(`browser errors: ${errors.join(" | ")}`);
  if (report.crossOriginIsolated !== false) fail(`expected crossOriginIsolated === false, got ${report.crossOriginIsolated}`);
  if (!report.allArrayBuffers) fail("not all worker results were non-empty ArrayBuffers");
  if (report.pdfHead !== "%PDF-1.7") fail(`worker PDF header mismatch: ${JSON.stringify(report.pdfHead)}`);
  if (report.glbHead !== "glTF") fail(`worker GLB header mismatch: ${JSON.stringify(report.glbHead)}`);
  if (!report.hasGbxml) fail("worker gbXML export invalid");
  if (!report.hasIfc4x3) fail("worker IFC4X3_ADD2 export invalid");
  if (!report.hasRouteOps) fail("worker routeSystem('all') did not return opsJson delta");
  if (!(report.impCount > 0)) fail(`worker importIfc returned count=${report.impCount}`);
  if (report.nearestHit !== "COL_L0_2") fail(`worker spatialQuery nearest expected COL_L0_2, got ${report.nearestHit}`);
  if (!report.hasSketchOps) fail("worker applySketchBatch missing opsJson");
  if (report.abortedName !== "AbortError") fail(`worker cancel expected AbortError, got ${report.abortedName}`);
  if (report.timerTicks < 1) fail("main thread timer did not tick during worker execution");

  console.log(
    `T29.1 Playwright judge: passed (crossOriginIsolated=false, pdf=${report.pdfBytes}B, ticks=${report.timerTicks}, maxGap=${report.maxGapMs.toFixed(1)}ms, total=${report.totalMs.toFixed(1)}ms)`,
  );
} finally {
  if (browser) await browser.close();
  server.close();
}
