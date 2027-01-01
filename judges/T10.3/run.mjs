// External judge for T10.3 (packages/web-viewport): Playwright + system Chrome, headless.
// Tests v2 PBR materials, glass transparency, setQuality, setSun, setStyle, setVisibility,
// and mountThree zero-copy wasm buffers.
import { oracle, CHROME, CHROME_ARGS, ROOT } from "../lib/oracle.mjs";
import fs from "node:fs";
import { serve, deadline, importMap } from "./serve.mjs";

deadline(90_000, "T10.3 browser checks");
class JudgeFail extends Error {}
const fail = (m) => { throw new JudgeFail(m); };
const check = (cond, m) => { if (!cond) fail(m); };

const ref = (id) => ({ ref: id });
const OPS = JSON.stringify({
  schema: 2,
  ops: [
    { op: "create", id: "L0", kind: "Level", props: { elevation: 0 } },
    { op: "create", id: "L1", kind: "Level", props: { elevation: 3 } },
    { op: "create", id: "M_RED", kind: "Material", props: { name: "brick", base_color: "#cc3322", roughness: 0.85 } },
    { op: "create", id: "M_GRN", kind: "Material", props: { name: "green", base_color: "#33aa44", roughness: 0.85 } },
    { op: "create", id: "M_BLU", kind: "Material", props: { name: "blue_steel", base_color: "#2255cc", roughness: 0.3, metallic: 0.8 } },
    { op: "create", id: "M_FRM", kind: "Material", props: { name: "frame", base_color: "#222222", roughness: 0.4 } },
    { op: "create", id: "M_GLS", kind: "Material", props: { name: "glass", base_color: "#cce8ff", roughness: 0.05, transmission: 0.88 } },
    { op: "create", id: "WT_R", kind: "WallType", props: { layer_thickness: [0.25], layer_material: [ref("M_RED")] } },
    { op: "create", id: "WT_G", kind: "WallType", props: { layer_thickness: [0.25], layer_material: [ref("M_GRN")] } },
    { op: "create", id: "WL", kind: "Wall", props: { level: ref("L0"), x1: -4, y1: 0, x2: -1, y2: 0, height: 3, type: ref("WT_R") } },
    { op: "create", id: "WR", kind: "Wall", props: { level: ref("L0"), x1: 1, y1: 0, x2: 4, y2: 0, height: 3, type: ref("WT_G") } },
    { op: "create", id: "COL", kind: "Column", props: { x: 0, y: 0, base: ref("L0"), top: ref("L1"), section_b: 0.8, section_h: 0.8, material: ref("M_BLU") } },
    { op: "create", id: "WIN", kind: "Opening", props: {
      host: ref("WL"), kind: "window", offset: 0.8, sill: 0.8, width: 1.4, height: 1.4,
      frame_width: 0.06, frame_depth: 0.1, mullions_x: 0, mullions_y: 0,
      frame_material: ref("M_FRM"), glass_material: ref("M_GLS"),
    } },
    { op: "create", id: "WBACK", kind: "Wall", props: { level: ref("L0"), x1: -4, y1: 2.5, x2: -1, y2: 2.5, height: 3, type: ref("WT_G") } },
  ],
});

const W = 400, H = 300, EYE = [0, -10, 1.5], TARGET = [0, 0, 1.5], FOV = 0.7;

const { chromium } = await oracle("playwright-core");
const PAGE = fs.readFileSync(new URL("./page.html", import.meta.url), "utf8").replace("__IMPORTMAP__", importMap(ROOT));
const srv = await serve(ROOT, { overrides: { "/judges/T10.3/page.html": { type: "text/html; charset=utf-8", body: PAGE } } });
const base = `http://localhost:${srv.port}/judges/T10.3/page.html`;
const browser = await chromium.launch({ executablePath: CHROME, headless: true, args: ["--enable-unsafe-webgpu", ...CHROME_ARGS] });
const errors = [];

const frames = (page) => page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(r)))));
async function shot(page, id) {
  await frames(page);
  const png = await page.locator(`#${id}`).screenshot();
  return page.evaluate(async (b64) => {
    const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    const bmp = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
    const c = new OffscreenCanvas(bmp.width, bmp.height);
    const x = c.getContext("2d");
    x.drawImage(bmp, 0, 0);
    const d = x.getImageData(0, 0, bmp.width, bmp.height);
    return { w: d.width, h: d.height, data: Array.from(d.data) };
  }, png.toString("base64"));
}
const px = (img, [x, y]) => { const i = (y * img.w + x) * 4; return img.data.slice(i, i + 3); };
const dist = (a, b) => Math.max(...a.map((v, i) => Math.abs(v - b[i])));

let exitCode = 0;
try {
  const ctx = await browser.newContext({ viewport: { width: 800, height: 600 }, deviceScaleFactor: 1 });
  const page = await ctx.newPage();
  page.setDefaultTimeout(20_000);
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(base);
  await page.waitForFunction(() => window.__pageReady === true);

  const setup = await page.evaluate(async ([opsJson, eye, target, fov]) => {
    try {
      const w = await import("bim-wasm");
      const exp = await w.default();
      window.__mem = w.memory instanceof WebAssembly.Memory ? w.memory : exp.memory;
      window.__vpmod = await import("/packages/web-viewport/dist/index.js");
      window.__model = w.Model.fromOps(opsJson);
      const canvas = document.getElementById("view");
      const vp = await window.__vpmod.createViewport(canvas, window.__model, { backend: "auto" });
      window.__vp = vp;
      vp.setCamera(eye, target, fov);
      return {
        ok: true,
        backend: vp.backend,
        missing: ["setQuality", "setSun", "setStyle", "setVisibility"].filter((f) => typeof vp[f] !== "function"),
      };
    } catch (e) { return { ok: false, err: String(e && e.stack || e) }; }
  }, [OPS, EYE, TARGET, FOV]);

  check(setup.ok, `setup failed: ${setup.err}`);
  check(setup.missing.length === 0, `Viewport missing v2 methods: ${setup.missing.join(", ")}`);

  // 1. Realistic presentation render: left wall red vs right wall green vs centre column blue
  await page.evaluate(() => {
    window.__vp.setQuality("presentation");
    window.__vp.setStyle("realistic");
    window.__vp.setSun(30, 45);
  });
  const imgReal = await shot(page, "view");
  const cLeft = px(imgReal, [Math.round(W * 0.25), Math.round(H * 0.5)]);
  const cMid = px(imgReal, [Math.round(W * 0.5), Math.round(H * 0.5)]);
  const cRight = px(imgReal, [Math.round(W * 0.75), Math.round(H * 0.5)]);
  check(dist(cLeft, cRight) > 25, `realistic PBR walls not distinct: left=${cLeft} right=${cRight}`);
  check(dist(cMid, cLeft) > 20 || dist(cMid, cRight) > 20, `realistic PBR column ${cMid} not distinct from walls`);

  // 2. setStyle("clay") unifies colors
  await page.evaluate(() => window.__vp.setStyle("clay"));
  const imgClay = await shot(page, "view");
  const clayLeft = px(imgClay, [Math.round(W * 0.25), Math.round(H * 0.5)]);
  const clayRight = px(imgClay, [Math.round(W * 0.75), Math.round(H * 0.5)]);
  check(dist(clayLeft, clayRight) < dist(cLeft, cRight), `clay style did not reduce color difference vs realistic`);

  // 3. setQuality("interactive") + setSun + setStyle back to realistic
  await page.evaluate(() => {
    window.__vp.setStyle("realistic");
    window.__vp.setQuality("interactive");
    window.__vp.setSun(180, 35);
  });
  await shot(page, "view");

  // 4. setVisibility hides Column
  await page.evaluate(() => {
    window.__vp.setQuality("presentation");
    window.__vp.setVisibility({ hideKinds: ["Column"] });
  });
  const imgHide = await shot(page, "view");
  const midAfter = px(imgHide, [Math.round(W * 0.5), Math.round(H * 0.5)]);
  check(dist(midAfter, cMid) > 20, `setVisibility({hideKinds:["Column"]}) did not hide the column (before=${cMid}, after=${midAfter})`);

  // 5. mountThree: zero-copy wasm memory views + PBR materials
  const mt = await page.evaluate(async () => {
    try {
      const THREE = await import("three");
      const g = window.__vpmod.mountThree(window.__model, THREE);
      const mem = window.__mem.buffer;
      let meshes = 0, hasPbr = false;
      const bad = [];
      g.traverse((o) => {
        if (!o.isMesh) return;
        meshes++;
        const mat = Array.isArray(o.material) ? o.material : [o.material];
        if (mat.some((m) => m && (m.isMeshStandardMaterial || m.isMeshPhysicalMaterial))) hasPbr = true;
        for (const [k, a] of Object.entries(o.geometry.attributes)) {
          const arr = a.isInterleavedBufferAttribute ? a.data.array : a.array;
          if (arr.buffer !== mem) bad.push(k);
        }
      });
      return { ok: true, meshes, hasPbr, bad: [...new Set(bad)] };
    } catch (e) { return { ok: false, err: String(e && e.stack || e) }; }
  });
  check(mt.ok, `mountThree threw: ${mt.err}`);
  check(mt.meshes > 0 && mt.hasPbr, `mountThree missing meshes (${mt.meshes}) or PBR materials (${mt.hasPbr})`);
  check(mt.bad.length === 0, `mountThree attributes not backed by wasm memory: ${mt.bad.join(", ")}`);

  console.log(`T10.3 browser test passed (${setup.backend})`);
} catch (e) {
  exitCode = 1;
  if (e instanceof JudgeFail) console.error(`JUDGE FAIL: ${e.message}`);
  else console.error(`JUDGE FAIL: unexpected error: ${e && e.stack || e}`);
  if (errors.length) console.error(`page errors: ${errors.slice(0, 5).join(" | ")}`);
} finally {
  await browser.close().catch(() => {});
  await srv.close();
}
process.exit(exitCode);
