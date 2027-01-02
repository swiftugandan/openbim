// External judge for T18.3:
// 1. Verifies bim-wasm 12-float zero-copy materials() buffer + entityFlags() in pkg-node and pkg-web.
// 2. Renders WebGL2 (and WebGPU if available) stills via Playwright + headless Chrome alongside
//    matching native `bim render` stills so compare.py can check colorimetry, sky gradient,
//    triplanar PBR variance vs flat Clay/Technical, terrain horizon fade, neutral section caps,
//    and progressive ~100 ms shadow pass settling.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { oracle, CHROME, CHROME_ARGS, ROOT } from "../lib/oracle.mjs";
import { serve, deadline, importMap } from "../T8.1/serve.mjs";

const [bim, tmp] = process.argv.slice(2);
if (!bim || !tmp) {
  console.error("usage: node check.mjs <bim> <tmp>");
  process.exit(2);
}

deadline(120_000, "T18.3 browser + parity checks");
class JudgeFail extends Error {}
const fail = (m) => { throw new JudgeFail(m); };
const check = (cond, m) => { if (!cond) fail(m); };

const ref = (id) => ({ ref: id });
const create = (id, kind, props) => ({ op: "create", id, kind, props });
const opsDoc = (...ops) => JSON.stringify({ schema: 3, ops });

function runBim(args) {
  const r = spawnSync(bim, args, { encoding: "utf8", timeout: 45_000 });
  if (r.status !== 0) fail(`bim ${args.join(" ")} exited ${r.status}: ${r.stderr}`);
  return r.stdout;
}

function makeNativeRender(name, opsJson, eye, target, size, fovDeg, sun, extra = []) {
  const proj = path.join(tmp, `proj_${name}`);
  const opsPath = path.join(tmp, `ops_${name}.json`);
  const outPng = path.join(tmp, `${name}.png`);
  fs.writeFileSync(opsPath, opsJson);
  runBim(["init", proj]);
  runBim(["apply", proj, opsPath]);
  runBim([
    "render", proj,
    "--eye", eye.join(","),
    "--target", target.join(","),
    "--size", `${size[0]}x${size[1]}`,
    "--fov", String(fovDeg),
    "--sun", sun.join(","),
    "--out", outPng,
    ...extra,
  ]);
  return outPng;
}

// ------------------------------------------------------------------ scenes
// 1. All 7 procedural textures + auto-inferred brick material + non-textured steel
const texSpecs = [
  ["brick",    -9.0, 1, 0.85, { name: "facing_brick", base_color: "#a84632", roughness: 0.85, texture: "brick", texture_scale: 0.85 }],
  ["slate",    -6.0, 2, 0.90, { name: "roof_slate",   base_color: "#45505e", roughness: 0.65, texture: "slate", texture_scale: 0.90 }],
  ["wood",     -3.0, 3, 1.20, { name: "oak_timber",   base_color: "#8f623d", roughness: 0.58, texture: "wood",  texture_scale: 1.20 }],
  ["concrete",  0.0, 4, 2.00, { name: "cast_conc",    base_color: "#8c9196", roughness: 0.85, texture: "concrete", texture_scale: 2.00 }],
  ["plaster",   3.0, 5, 1.50, { name: "skim_plaster", base_color: "#e8e3d9", roughness: 0.90, texture: "plaster", texture_scale: 1.50 }],
  ["grass",     6.0, 6, 2.50, { name: "lawn_turf",    base_color: "#4e7a34", roughness: 0.95, texture: "grass", texture_scale: 2.50 }],
  ["tile",      9.0, 7, 0.60, { name: "ceramic_tile", base_color: "#b86b4a", roughness: 0.45, texture: "tile",  texture_scale: 0.60 }],
];
const texOpsArr = [create("L0", "Level", { elevation: 0.0 })];
for (const [name, xc, , , mprops] of texSpecs) {
  texOpsArr.push(
    create(`M_${name}`, "Material", mprops),
    create(`WT_${name}`, "WallType", { layer_thickness: [0.25], layer_material: [ref(`M_${name}`)] }),
    create(`W_${name}`, "Wall", { level: ref("L0"), x1: xc - 1.15, y1: 0.0, x2: xc + 1.15, y2: 0.0, height: 3.0, type: ref(`WT_${name}`) }),
  );
}
// Auto-inferred brick without explicit texture prop
texOpsArr.push(
  create("M_AUTO", "Material", { name: "heritage brick", base_color: "#a84632", roughness: 0.85, hatch_pattern: "brick", texture_scale: 0.55 }),
  create("WT_AUTO", "WallType", { layer_thickness: [0.25], layer_material: [ref("M_AUTO")] }),
  create("W_AUTO", "Wall", { level: ref("L0"), x1: -1.0, y1: 12.0, x2: 1.0, y2: 12.0, height: 2.0, type: ref("WT_AUTO") }),
);
const TEX_OPS = opsDoc(...texOpsArr);

// 2. Colorimetry parity scene (brick, grass, sunlit white plaster facing -y)
const COLOR_OPS = opsDoc(
  create("L0", "Level", { elevation: 0.0 }),
  create("M_BRICK", "Material", { name: "facing_brick", base_color: "#a84632", roughness: 0.85, texture: "brick", texture_scale: 0.85 }),
  create("M_GRASS", "Material", { name: "lawn_turf", base_color: "#4f7d32", roughness: 0.95, texture: "grass", texture_scale: 2.50 }),
  create("M_WHITE", "Material", { name: "white_plaster", base_color: "#ffffff", roughness: 0.90, texture: "plaster", texture_scale: 1.50 }),
  create("WT_B", "WallType", { layer_thickness: [0.25], layer_material: [ref("M_BRICK")] }),
  create("WT_G", "WallType", { layer_thickness: [0.25], layer_material: [ref("M_GRASS")] }),
  create("WT_W", "WallType", { layer_thickness: [0.25], layer_material: [ref("M_WHITE")] }),
  create("W_B", "Wall", { level: ref("L0"), x1: -4.6, y1: 0, x2: -1.8, y2: 0, height: 3.0, type: ref("WT_B") }),
  create("W_G", "Wall", { level: ref("L0"), x1: -1.4, y1: 0, x2: 1.4, y2: 0, height: 3.0, type: ref("WT_G") }),
  create("W_W", "Wall", { level: ref("L0"), x1: 1.8, y1: 0, x2: 4.6, y2: 0, height: 3.0, type: ref("WT_W") }),
);

// 3. Site terrain horizon fade scene
const SITE_OPS = opsDoc(
  create("M_GRASS", "Material", { name: "lawn", base_color: "#4f7d32", roughness: 0.95, texture: "grass", texture_scale: 2.5 }),
  create("SITE_1", "Site", {
    name: "Fade Plot",
    ground_elevation: 0.0,
    earth_depth: 0.0,
    terrain_vertices: [-25.0, -25.0, 0.0, 25.0, -25.0, 0.0, 25.0, 25.0, 0.0, -25.0, 25.0, 0.0],
    terrain_triangles: [0, 1, 2, 0, 2, 3],
    material: ref("M_GRASS"),
  }),
);

// 4. Progressive shadow settling scene (tall occluder casting shadow onto wide ground slab)
const SHADOW_OPS = opsDoc(
  create("L0", "Level", { elevation: 0.0 }),
  create("M_FLOOR", "Material", { name: "matte_slab", base_color: "#d8d8d8", roughness: 0.92, texture: "none" }),
  create("M_CAST", "Material", { name: "cast_wall", base_color: "#808080", roughness: 0.85, texture: "none" }),
  create("SLAB", "Slab", { level: ref("L0"), boundary: [-10, -10, 10, -10, 10, 10, -10, 10], thickness: 0.2, material: ref("M_FLOOR") }),
  create("WT_C", "WallType", { layer_thickness: [0.6], layer_material: [ref("M_CAST")] }),
  create("OCC", "Wall", { level: ref("L0"), x1: 2.0, y1: -2.0, x2: 2.0, y2: 2.0, height: 4.0, type: ref("WT_C") }),
);

// 5. Section box neutral cap scene
const CAP_OPS = opsDoc(
  create("L0", "Level", { elevation: 0.0 }),
  create("M_CONC", "Material", { name: "concrete", base_color: "#9aa0a6", roughness: 0.85, texture: "concrete" }),
  create("WT_CONC", "WallType", { layer_thickness: [1.0], layer_material: [ref("M_CONC")] }),
  create("W_CAP", "Wall", { level: ref("L0"), x1: -3.0, y1: 0.0, x2: 3.0, y2: 0.0, height: 3.0, type: ref("WT_CONC") }),
);

// 6. Empty sky-only scene
const EMPTY_OPS = opsDoc(create("L0", "Level", { elevation: 0.0 }));

// ------------------------------------------------------------------ 1. Node zero-copy 12-float verification
const nodeMod = await import(pathToFileURL(path.join(ROOT, "packages/bim-wasm/pkg-node/bim_wasm.js")).href);
const nodeModel = nodeMod.Model.fromOps(TEX_OPS);
const matsNode = nodeModel.materials();
check(matsNode instanceof Float32Array, "pkg-node materials() must be Float32Array");
check(matsNode.buffer === nodeMod.memory.buffer, "pkg-node materials() must be zero-copy view on memory.buffer");
check(matsNode.length % 12 === 0 && matsNode.length >= 12 * 8, `pkg-node materials() len=${matsNode.length} invalid`);

const foundTex = new Map();
for (let i = 0; i < matsNode.length; i += 12) {
  check(matsNode[i + 10] === 0 && matsNode[i + 11] === 0, `material ${i / 12} padding floats must be 0`);
  const tid = Math.round(matsNode[i + 8]);
  const scale = matsNode[i + 9];
  if (tid > 0) {
    if (!foundTex.has(tid)) foundTex.set(tid, []);
    foundTex.get(tid).push(scale);
  }
}
for (const [name, , tid, scale] of texSpecs) {
  const scales = foundTex.get(tid) ?? [];
  check(scales.some((s) => Math.abs(s - scale) < 1e-4), `pkg-node missing ${name} (id=${tid}, scale=${scale}); got ${JSON.stringify([...foundTex.entries()])}`);
}
// Verify auto-inferred brick scale 0.55 packed with texture_id=1
check((foundTex.get(1) ?? []).some((s) => Math.abs(s - 0.55) < 1e-4), "auto-inferred brick (id=1, scale=0.55) missing in materials()");

const siteModelNode = nodeMod.Model.fromOps(SITE_OPS);
const flagsNode = siteModelNode.entityFlags();
check(flagsNode instanceof Uint32Array, "pkg-node entityFlags() must be Uint32Array");
check(flagsNode.buffer === nodeMod.memory.buffer, "pkg-node entityFlags() must be zero-copy view on memory.buffer");
check(flagsNode.length >= 1 && (flagsNode[0] & 1) === 1, `Site entityFlags()[0] expected bit 0 set, got ${flagsNode[0]}`);
const wallFlagsNode = nodeModel.entityFlags();
for (let i = 0; i < wallFlagsNode.length; i++) {
  check((wallFlagsNode[i] & 1) === 0, `non-Site entity ${i} unexpectedly has Site flag bit 0 set`);
}
console.log(`  [ok] pkg-node 12-float zero-copy materials (${matsNode.length / 12} entries) + entityFlags verified`);

// ------------------------------------------------------------------ 2. Native reference stills
const COLOR_EYE = [0.0, -9.0, 1.5], COLOR_TGT = [0.0, 0.0, 1.5], COLOR_SZ = [360, 200], COLOR_FOV_DEG = 45, COLOR_SUN = [168, 28];
const SITE_EYE = [0.0, -12.0, 3.0], SITE_TGT = [0.0, 22.0, 0.5], SITE_SZ = [320, 240], SITE_FOV_DEG = 45, SITE_SUN = [140, 40];
const SKY_EYE = [0.0, -10.0, 2.0], SKY_TGT = [0.0, 10.0, 8.0], SKY_SZ = [320, 240], SKY_FOV_DEG = 55;

makeNativeRender("colorimetry_native", COLOR_OPS, COLOR_EYE, COLOR_TGT, COLOR_SZ, COLOR_FOV_DEG, COLOR_SUN, ["--style", "realistic", "--quality", "presentation", "--no-ssao"]);
makeNativeRender("site_native", SITE_OPS, SITE_EYE, SITE_TGT, SITE_SZ, SITE_FOV_DEG, SITE_SUN, ["--style", "realistic", "--quality", "presentation", "--no-ssao"]);
makeNativeRender("sky_native", EMPTY_OPS, SKY_EYE, SKY_TGT, SKY_SZ, SKY_FOV_DEG, [35, 45], ["--style", "realistic", "--quality", "presentation", "--no-ssao"]);

// ------------------------------------------------------------------ 3. Playwright browser renders
const { chromium } = await oracle("playwright-core");
const PAGE = fs.readFileSync(new URL("./page.html", import.meta.url), "utf8").replace("__IMPORTMAP__", importMap(ROOT));
const srv = await serve(ROOT, { overrides: { "/judges/T18.3/page.html": { type: "text/html; charset=utf-8", body: PAGE } } });
const base = `http://localhost:${srv.port}/judges/T18.3/page.html`;
const browser = await chromium.launch({ executablePath: CHROME, headless: true, args: ["--enable-unsafe-webgpu", ...CHROME_ARGS] });
const errors = [];

const deg2rad = (d) => (d * Math.PI) / 180;

async function captureCanvas(page, selector, outFile) {
  const png = await page.locator(selector).screenshot();
  fs.writeFileSync(outFile, png);
}

try {
  const ctx = await browser.newContext({ viewport: { width: 1000, height: 600 }, deviceScaleFactor: 1 });
  const page = await ctx.newPage();
  page.setDefaultTimeout(25_000);
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(base);
  await page.waitForFunction(() => window.__pageReady === true);

  const info = await page.evaluate(async () => {
    const w = await import("bim-wasm");
    const exp = await w.default();
    window.__w = w;
    window.__mem = w.memory instanceof WebAssembly.Memory ? w.memory : exp.memory;
    window.__vpmod = await import("/packages/web-viewport/dist/index.js");
    const hasGpu = !!(navigator.gpu && await navigator.gpu.requestAdapter());
    return { hasGpu };
  });

  // Render helper on #gl (WebGL2)
  async function renderGL(opsJson, size, eye, target, fovDeg, sun, opts, outName) {
    await page.evaluate(async ([opsJson, size, eye, target, fovRad, sun, opts]) => {
      const c = document.getElementById("gl");
      if (window.__vp) {
        window.__vp.dispose();
        window.__vp = null;
      }
      c.width = size[0];
      c.height = size[1];
      c.style.width = `${size[0]}px`;
      c.style.height = `${size[1]}px`;
      const m = window.__w.Model.fromOps(opsJson);
      const mats = m.materials();
      if (mats.buffer !== window.__mem.buffer || mats.length % 12 !== 0) {
        throw new Error(`pkg-web materials() invariant failed: len=${mats.length}`);
      }
      const vp = await window.__vpmod.createViewport(c, m, { backend: "webgl2" });
      window.__vp = vp;
      vp.setCamera(eye, target, fovRad);
      vp.setSun(sun[0], sun[1]);
      vp.setStyle(opts.style ?? "realistic");
      if (opts.sectionBox) vp.setSectionBox(opts.sectionBox[0], opts.sectionBox[1]);
      if (opts.quality) vp.setQuality(opts.quality);
      await window.__frames(4);
    }, [opsJson, size, eye, target, deg2rad(fovDeg), sun, opts]);
    await captureCanvas(page, "#gl", path.join(tmp, outName));
  }

  // A. Colorimetry parity (brick, grass, white plaster)
  await renderGL(COLOR_OPS, COLOR_SZ, COLOR_EYE, COLOR_TGT, COLOR_FOV_DEG, COLOR_SUN, { style: "realistic", quality: "presentation" }, "colorimetry_web.png");

  // B. WebGPU colorimetry parity if adapter exists
  if (info.hasGpu) {
    const gpuOk = await page.evaluate(async ([opsJson, size, eye, target, fovRad, sun]) => {
      try {
        const c = document.getElementById("gpu");
        c.width = size[0];
        c.height = size[1];
        c.style.width = `${size[0]}px`;
        const m = window.__w.Model.fromOps(opsJson);
        const vp = await window.__vpmod.createViewport(c, m, { backend: "webgpu" });
        window.__vpGpu = vp;
        vp.setCamera(eye, target, fovRad);
        vp.setSun(sun[0], sun[1]);
        vp.setStyle("realistic");
        vp.setQuality("presentation");
        const deadline = performance.now() + 20000;
        while (vp.frameStats().frames < 1 && performance.now() < deadline) {
          await new Promise((r) => setTimeout(r, 50));
        }
        await window.__frames(2);
        return vp.backend === "webgpu" && vp.frameStats().frames >= 1;
      } catch (e) {
        return String(e);
      }
    }, [COLOR_OPS, COLOR_SZ, COLOR_EYE, COLOR_TGT, deg2rad(COLOR_FOV_DEG), COLOR_SUN]);
    check(gpuOk === true, `WebGPU render failed: ${gpuOk}`);
    await captureCanvas(page, "#gpu", path.join(tmp, "colorimetry_webgpu.png"));
  }

  // C. All 7 triplanar procedural textures (Realistic vs Clay vs Technical)
  const TEX_SZ = [840, 192], TEX_EYE = [0, -18.5, 1.5], TEX_TGT = [0, 0, 1.5], TEX_FOV_DEG = 20, TEX_SUN = [155, 32];
  await renderGL(TEX_OPS, TEX_SZ, TEX_EYE, TEX_TGT, TEX_FOV_DEG, TEX_SUN, { style: "realistic", quality: "presentation" }, "tex_real.png");
  await renderGL(TEX_OPS, TEX_SZ, TEX_EYE, TEX_TGT, TEX_FOV_DEG, TEX_SUN, { style: "clay", quality: "presentation" }, "tex_clay.png");
  await renderGL(TEX_OPS, TEX_SZ, TEX_EYE, TEX_TGT, TEX_FOV_DEG, TEX_SUN, { style: "technical", quality: "presentation" }, "tex_tech.png");

  // D. Sky dome gradient
  await renderGL(EMPTY_OPS, SKY_SZ, SKY_EYE, SKY_TGT, SKY_FOV_DEG, [35, 45], { style: "realistic", quality: "presentation" }, "sky_web.png");

  // E. Site terrain horizon fade
  await renderGL(SITE_OPS, SITE_SZ, SITE_EYE, SITE_TGT, SITE_FOV_DEG, SITE_SUN, { style: "realistic", quality: "presentation" }, "site_web.png");

  // F. Progressive soft shadow settling (~100 ms after setCamera)
  const earlyDataUrl = await page.evaluate(async ([opsJson, size, eye, target, fovRad, sun]) => {
    const c = document.getElementById("gl");
    if (window.__vp) window.__vp.dispose();
    c.width = size[0];
    c.height = size[1];
    c.style.width = `${size[0]}px`;
    c.style.height = `${size[1]}px`;
    const m = window.__w.Model.fromOps(opsJson);
    const vp = await window.__vpmod.createViewport(c, m, { backend: "webgl2" });
    window.__vp = vp;
    vp.setSun(sun[0], sun[1]);
    vp.setStyle("realistic");
    vp.setQuality("presentation");
    vp.setCamera(eye, target, fovRad); // drops immediately to interactive + starts 100 ms timer
    await window.__frames(2);
    return c.toDataURL("image/png");
  }, [SHADOW_OPS, [320, 240], [0, -7, 7], [0, 0, 0], deg2rad(50), [90, 35]]);
  fs.writeFileSync(path.join(tmp, "shadow_early.png"), Buffer.from(earlyDataUrl.split(",")[1], "base64"));
  await page.waitForTimeout(260);
  await page.evaluate(() => window.__frames(3));
  await captureCanvas(page, "#gl", path.join(tmp, "shadow_settled.png"));

  // G. Section box neutral cap (no forced terracotta)
  await renderGL(CAP_OPS, [320, 240], [0, -8, 1.5], [0, 0, 1.5], 45, [180, 35], {
    style: "realistic",
    quality: "presentation",
    sectionBox: [[-5, 0, -1], [5, 5, 5]],
  }, "cap_web.png");

  // Write metadata for compare.py
  fs.writeFileSync(path.join(tmp, "meta.json"), JSON.stringify({ hasGpu: info.hasGpu }));
  console.log(`  [ok] Playwright renders captured (webgpu=${info.hasGpu})`);
} catch (e) {
  console.error(e instanceof JudgeFail ? `JUDGE FAIL: ${e.message}` : `JUDGE FAIL: unexpected error: ${e?.stack ?? e}`);
  if (errors.length) console.error(`page errors: ${errors.slice(0, 5).join(" | ")}`);
  await browser.close().catch(() => {});
  await srv.close();
  process.exit(1);
} finally {
  await browser.close().catch(() => {});
  await srv.close();
}
