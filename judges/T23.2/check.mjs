#!/usr/bin/env node
import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { createRequire } from "node:module";

const root = process.argv[2] || path.resolve(import.meta.dirname, "../..");
const require = createRequire(import.meta.url);

// ---------------------------------------------------------------------------
// 1. bim-wasm pkg-node zero-copy canonical instanced views & removed flat API
// ---------------------------------------------------------------------------
const wasmNode = require(path.join(root, "packages/bim-wasm/pkg-node/bim_wasm.js"));
const { Model, memory } = wasmNode;

const sampleOps = JSON.stringify({
  schema: 4,
  ops: [
    { op: "create", id: "PH_EX", kind: "Phase", props: { name: "Existing", order: 1 } },
    { op: "create", id: "PH_NEW", kind: "Phase", props: { name: "New", order: 2 } },
    { op: "create", id: "OPT_A", kind: "DesignOption", props: { name: "A", set: "Facade", is_primary: true } },
    { op: "create", id: "OPT_B", kind: "DesignOption", props: { name: "B", set: "Facade", is_primary: false } },
    { op: "create", id: "L0", kind: "Level", props: { elevation: 0.0, name: "Ground" } },
    {
      op: "create",
      id: "M_BRICK",
      kind: "Material",
      props: { name: "brick", base_color: "#a84632", roughness: 0.85, texture: "brick", texture_scale: 0.85 },
    },
    {
      op: "create",
      id: "M_GRASS",
      kind: "Material",
      props: { name: "lawn", base_color: "#4f7d32", roughness: 0.95, texture: "grass", texture_scale: 2.5 },
    },
    {
      op: "create",
      id: "M_GLASS",
      kind: "Material",
      props: { name: "glass", base_color: "#9bc7df", roughness: 0.08, transmission: 0.85 },
    },
    {
      op: "create",
      id: "WT",
      kind: "WallType",
      props: { layer_thickness: [0.2], layer_material: [{ ref: "M_BRICK" }], layer_role: ["cladding"] },
    },
    {
      op: "create",
      id: "W1",
      kind: "Wall",
      props: { level: { ref: "L0" }, x1: 0, y1: 0, x2: 5, y2: 0, height: 3.0, type: { ref: "WT" }, phase_created: { ref: "PH_EX" } },
    },
    {
      op: "create",
      id: "W2",
      kind: "Wall",
      props: { level: { ref: "L0" }, x1: 0, y1: 4, x2: 5, y2: 4, height: 3.0, type: { ref: "WT" }, phase_created: { ref: "PH_EX" }, phase_demolished: { ref: "PH_NEW" } },
    },
    {
      op: "create",
      id: "W3",
      kind: "Wall",
      props: { level: { ref: "L0" }, x1: 7, y1: 0, x2: 7, y2: 4, height: 3.0, type: { ref: "WT" }, phase_created: { ref: "PH_NEW" }, design_option: { ref: "OPT_B" } },
    },
    {
      op: "create",
      id: "S1",
      kind: "Site",
      props: {
        latitude: 51.5074,
        longitude: -0.1278,
        true_north_angle: 0.0,
        ground_elevation: 0.0,
        earth_depth: 0.8,
        terrain_vertices: [-20, -20, 0, 20, -20, 0, 20, 20, 0, -20, 20, 0],
        terrain_triangles: [0, 1, 2, 0, 2, 3],
        material: { ref: "M_GRASS" },
      },
    },
  ],
});

const model = Model.fromOps(sampleOps);

// Confirm flat world-space views are completely removed.
for (const removed of ["positions", "normals", "indices", "triangleEntity", "triangleMaterial"]) {
  assert.equal(typeof model[removed], "undefined", `removed flat export model.${removed} must not exist`);
}

// Confirm all canonical instanced views are zero-copy over memory.buffer.
const canonicalMethods = [
  "familyPositions",
  "familyNormals",
  "familyIndices",
  "familyTriangleMaterial",
  "familyRanges",
  "instances",
  "instanceMesh",
  "instanceEntity",
  "materials",
  "entityFlags",
];
for (const m of canonicalMethods) {
  const view = model[m]();
  assert.equal(view.buffer, memory.buffer, `model.${m}().buffer must equal wasm memory.buffer`);
}

const famCount = model.familyRanges().length / 4;
const instCount = model.instanceMesh().length;
assert.ok(instCount >= 3, `expected >=3 instances, got ${instCount}`);
assert.ok(famCount < instCount, `expected family dedup (${famCount} < ${instCount})`);

// Site flag bit 0 check.
let foundSite = false;
for (let i = 0; i < model.entityFlags().length; i++) {
  if (model.entityName(i) === "S1") {
    assert.equal(model.entityFlags()[i] & 1, 1, "Site must set bit 0");
    foundSite = true;
  } else {
    assert.equal(model.entityFlags()[i] & 1, 0, "Non-Site must clear bit 0");
  }
}
assert.ok(foundSite, "S1 Site entity must exist");

// Phase & DesignOption filter check.
model.setPhase("PH_NEW", "OPT_B");
let foundDemo = false;
let foundOptB = false;
for (let i = 0; i < model.entityFlags().length; i++) {
  const name = model.entityName(i);
  if (name === "W2") {
    assert.equal((model.entityFlags()[i] & 2) !== 0, true, "W2 must have PhaseDemolished bit 1 in PH_NEW");
    foundDemo = true;
  }
  if (name === "W3") foundOptB = true;
}
assert.ok(foundDemo, "W2 must be present and flagged demolished in PH_NEW");
assert.ok(foundOptB, "W3 (OPT_B) must be visible when option OPT_B selected");

// Restore clean default view.
model.setPhase(null, null);
console.log(`==> bim-wasm canonical check PASS (families=${famCount}, instances=${instCount})`);

// ---------------------------------------------------------------------------
// 2. Shader manifest parity, solarPosition parity, 100k LOD & mountThree
// ---------------------------------------------------------------------------
const wv = await import(path.join(root, "packages/web-viewport/dist/index.js"));

for (const name of ["pbr", "shadow", "pick", "cap", "sky", "outline", "composite"]) {
  const mod = wv.BIM_SHADERS.modules[name];
  assert.ok(mod && mod.wgsl.length > 0, `missing WGSL for ${name}`);
  assert.ok(Object.keys(mod.glsl).length > 0, `missing GLSL for ${name}`);
  for (const [ep, glsl] of Object.entries(mod.glsl)) {
    assert.ok(glsl.startsWith("#version 300 es"), `${name}::${ep} missing #version 300 es`);
  }
}
assert.ok(wv.BIM_SHADERS.modules.pbr.glsl.fs_color_only.includes("fwidth("), "pbr GLSL missing fwidth AA");
assert.ok(wv.BIM_SHADERS.modules.pbr.glsl.fs_color_only.includes("aces_filmic"), "pbr GLSL missing ACES");
assert.ok(wv.BIM_SHADERS.modules.pbr.glsl.fs_color_only.includes("linear_to_srgb"), "pbr GLSL missing sRGB");
console.log("==> bim-shaders JS bundle parity check PASS");

// Solar parity check between Rust bim_render::solar and TS solarPositionIso.
const iso = "2026-06-21T12:00:00Z";
const rustSolar = JSON.parse(model.solarPosition(iso));
const tsSolar = wv.solarPositionIso(iso, 51.5074, -0.1278, 0.0);
assert.ok(Math.abs(rustSolar.azimuthDeg - tsSolar.azimuthModelDeg) < 0.05, "solar azimuth drift");
assert.ok(Math.abs(rustSolar.elevationDeg - tsSolar.elevationDeg) < 0.05, "solar elevation drift");
console.log(`==> solar NOAA/Meeus parity PASS (az=${rustSolar.azimuthDeg.toFixed(2)}°, el=${rustSolar.elevationDeg.toFixed(2)}°)`);

// 100k+ spatial-chunk progressive LOD test.
const entries100k = new Array(100_000);
for (let i = 0; i < 100_000; i++) {
  const x = (i % 100) * 4;
  const y = Math.floor(i / 100) * 4;
  entries100k[i] = { instIndex: i, minX: x, minY: y, minZ: 0, maxX: x + 2, maxY: y + 2, maxZ: 3 };
}
const { chunks } = wv.buildSpatialChunks(0, entries100k, 40);
assert.ok(chunks.length > 100, `expected >100 spatial chunks for 100k model, got ${chunks.length}`);
const selected = wv.selectVisibleChunks(chunks, null, [0, 0, 10], 5000);
const totalSel = selected.reduce((s, c) => s + c.count, 0);
assert.ok(totalSel > 0 && totalSel <= 5000, `expected progressive budget <=5000, got ${totalSel}`);
assert.ok(
  Math.hypot(selected[0].cx, selected[0].cy) < Math.hypot(chunks[chunks.length - 1].cx, chunks[chunks.length - 1].cy),
  "nearest spatial chunk must be prioritized first",
);
console.log(`==> 100k spatial-chunk progressive LOD PASS (chunks=${chunks.length}, streamed=${totalSel})`);

// mountThree InstancedMesh check using minimal THREE stub.
function makeStubThree() {
  class Group {
    constructor() { this.children = []; }
    add(x) { this.children.push(x); }
  }
  class BufferGeometry {
    constructor() { this.attributes = {}; this.groups = []; this.index = null; }
    setAttribute(k, v) { this.attributes[k] = v; }
    setIndex(v) { this.index = v; }
    addGroup(start, count, matIndex) { this.groups.push({ start, count, matIndex }); }
  }
  class BufferAttribute {
    constructor(array, itemSize) { this.array = array; this.itemSize = itemSize; }
  }
  class Color { constructor(r, g, b) { this.r = r; this.g = g; this.b = b; } }
  class MeshStandardMaterial { constructor(p) { Object.assign(this, p); this.isMeshStandardMaterial = true; } }
  class MeshPhysicalMaterial { constructor(p) { Object.assign(this, p); this.isMeshPhysicalMaterial = true; } }
  class Matrix4 {
    constructor() { this.elements = new Float32Array(16); }
    fromArray(arr, off = 0) { for (let i = 0; i < 16; i++) this.elements[i] = arr[off + i]; return this; }
  }
  class InstancedMesh {
    constructor(geometry, material, count) {
      this.isInstancedMesh = true;
      this.geometry = geometry;
      this.material = material;
      this.count = count;
      this.instanceMatrix = { array: new Float32Array(count * 16), needsUpdate: false };
      this.userData = {};
    }
    setMatrixAt(i, m) { this.instanceMatrix.array.set(m.elements, i * 16); }
  }
  return {
    Group,
    BufferGeometry,
    BufferAttribute,
    Color,
    MeshStandardMaterial,
    MeshPhysicalMaterial,
    Matrix4,
    InstancedMesh,
    DoubleSide: 2,
  };
}
const stubGroup = wv.mountThree(model, makeStubThree());
assert.ok(stubGroup.children.length === famCount, `expected ${famCount} InstancedMesh nodes, got ${stubGroup.children.length}`);
const instancedTotal = stubGroup.children.reduce((s, c) => {
  assert.equal(c.isInstancedMesh, true, "child must be THREE.InstancedMesh");
  return s + c.count;
}, 0);
assert.equal(instancedTotal, instCount, "InstancedMesh total count must match model.instanceMesh()");
console.log(`==> mountThree THREE.InstancedMesh PASS (meshes=${stubGroup.children.length}, instances=${instancedTotal})`);

// ---------------------------------------------------------------------------
// 3. Playwright headless Chrome WebGL2 render + interactive gizmos check
// ---------------------------------------------------------------------------
const playwright = require(path.join(root, ".oracles/node/node_modules/playwright-core"));

const mime = {
  ".html": "text/html",
  ".js": "application/javascript",
  ".wasm": "application/wasm",
  ".css": "text/css",
};

const html = `<!doctype html>
<html>
<head><meta charset="utf-8"><title>T23.2 Viewport</title></head>
<body style="margin:0;background:#111;">
  <div id="wrap" style="position:relative;width:640px;height:400px;">
    <canvas id="c" width="640" height="400" style="width:640px;height:400px;display:block;"></canvas>
  </div>
  <script type="module">
    import init, { Model } from "/pkg-web/bim_wasm.js";
    import { createViewport } from "/wv/index.js";
    await init();
    const ops = ${JSON.stringify(sampleOps)};
    const model = Model.fromOps(ops);
    const canvas = document.getElementById("c");
    const vp = await createViewport(canvas, model, { backend: "webgl2" });
    vp.setCamera([12, -12, 8], [2.5, 2, 1.5], 0.8);
    vp.setDateTime("2026-06-21T12:00:00Z");
    vp.setQuality("presentation");
    window.__vp = vp;
    window.__model = model;
    window.__samplePixelSum = () => {
      const gl = canvas.getContext("webgl2");
      const buf = new Uint8Array(640 * 400 * 4);
      gl.readPixels(0, 0, 640, 400, gl.RGBA, gl.UNSIGNED_BYTE, buf);
      let sum = 0;
      let nonBg = 0;
      for (let i = 0; i < buf.length; i += 4) {
        sum += buf[i] + buf[i + 1] + buf[i + 2];
        if (Math.abs(buf[i] - 235) > 20 || Math.abs(buf[i + 1] - 240) > 20 || Math.abs(buf[i + 2] - 247) > 20) nonBg++;
      }
      return { sum, nonBg, center: [buf[(200 * 640 + 320) * 4], buf[(200 * 640 + 320) * 4 + 1], buf[(200 * 640 + 320) * 4 + 2]] };
    };
    window.__ready = true;
  </script>
</body>
</html>`;

const server = http.createServer((req, res) => {
  const urlPath = (req.url || "/").split("?")[0];
  if (urlPath === "/favicon.ico") {
    res.writeHead(204);
    res.end();
    return;
  }
  if (urlPath === "/") {
    res.writeHead(200, { "Content-Type": "text/html" });
    res.end(html);
    return;
  }
  let filePath = null;
  if (urlPath.startsWith("/pkg-web/")) {
    filePath = path.join(root, "packages/bim-wasm/pkg-web", urlPath.slice("/pkg-web/".length));
  } else if (urlPath.startsWith("/wv/")) {
    filePath = path.join(root, "packages/web-viewport/dist", urlPath.slice("/wv/".length));
  }
  if (!filePath || !fs.existsSync(filePath)) {
    res.writeHead(404);
    res.end("not found");
    return;
  }
  res.writeHead(200, { "Content-Type": mime[path.extname(filePath)] || "application/octet-stream" });
  fs.createReadStream(filePath).pipe(res);
});

await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const { port } = server.address();
const browser = await playwright.chromium.launch({
  executablePath: "/usr/bin/google-chrome",
  headless: true,
  args: [
    "--use-gl=angle",
    "--use-angle=swiftshader-webgl",
    "--enable-unsafe-swiftshader",
    "--ignore-gpu-blocklist",
    "--no-sandbox",
  ],
});

try {
  const page = await browser.newPage({ viewport: { width: 640, height: 400 } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(`pageerror: ${e.message}`));
  page.on("console", (m) => {
    if (m.type() === "error") errors.push(`console.error: ${m.text()}`);
  });

  await page.goto(`http://127.0.0.1:${port}/`, { waitUntil: "domcontentloaded" });
  await page.waitForFunction(() => window.__ready === true, { timeout: 20000 });
  await page.waitForTimeout(250);

  const before = await page.evaluate(() => window.__samplePixelSum());
  assert.ok(before.nonBg > 1000, `expected rendered scene pixels, got nonBg=${before.nonBg}`);

  // Test view cube orientation click changes rendered image!
  await page.click('[data-testid="view-cube"] [data-face="top"]');
  await page.waitForTimeout(250);
  const afterTop = await page.evaluate(() => window.__samplePixelSum());
  assert.notEqual(afterTop.sum, before.sum, "clicking view cube Top must change camera & rendered pixels");

  // Test setSectionBox activates 6 draggable face handles and drag updates dimension readout!
  await page.evaluate(() => {
    window.__vp.setCamera([14, -14, 9], [2.5, 2, 1.5], 0.8);
    window.__vp.setSectionBox([-2, -2, -1], [6, 6, 4]);
  });
  await page.waitForTimeout(250);
  const dimBefore = await page.textContent('[data-testid="dimension-gizmo"]');
  assert.ok(dimBefore && dimBefore.includes("Section: 8.00 × 8.00 × 5.00 m"), `unexpected dimBefore: ${dimBefore}`);

  const handleBox = await page.locator('[data-handle="maxX"]').boundingBox();
  assert.ok(handleBox, "maxX section-box handle must be visible");
  await page.mouse.move(handleBox.x + handleBox.width / 2, handleBox.y + handleBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(handleBox.x + handleBox.width / 2 + 60, handleBox.y + handleBox.height / 2, { steps: 4 });
  await page.mouse.up();
  await page.waitForTimeout(150);

  const dimAfter = await page.textContent('[data-testid="dimension-gizmo"]');
  assert.notEqual(dimAfter, dimBefore, `dragging maxX handle must update section box (${dimBefore} -> ${dimAfter})`);

  // Test GPU pick returns an entity name or null without errors.
  const picked = await page.evaluate(() => window.__vp.pick(320, 200));
  assert.ok(picked === null || typeof picked === "string", `unexpected pick result: ${picked}`);

  // Test setPhase updates live viewport cleanly.
  await page.evaluate(() => {
    window.__vp.setPhase("PH_NEW", "OPT_B");
    window.__vp.setDateTime("2026-12-21T15:30:00Z");
  });
  await page.waitForTimeout(150);

  assert.equal(errors.length, 0, `browser errors detected:\n${errors.join("\n")}`);
  console.log(`==> Playwright WebGL2 + gizmos PASS (nonBg=${before.nonBg}, dimBefore="${dimBefore}", dimAfter="${dimAfter}", picked=${JSON.stringify(picked)})`);
} finally {
  await browser.close();
  server.close();
}
