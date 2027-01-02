// Captures matching native `bim render` (wgpu) and Playwright WebGL2 stills on Oakridge House v3
// for visual parity checking in check.py (colorimetry/luminance, sky gradient, procedural PBR
// variance vs Clay/Technical, ACES highlight roll-off, and material-faithful section-box caps).
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { oracle, CHROME, CHROME_ARGS, ROOT } from "../lib/oracle.mjs";
import { serve, deadline, importMap } from "../T8.1/serve.mjs";

const [bim, house, tmp] = process.argv.slice(2);
if (!bim || !house || !tmp) {
  console.error("usage: node check_visual.mjs <bim> <house> <tmp>");
  process.exit(2);
}

deadline(120_000, "T20.1 visual parity capture");
const fail = (m) => { console.error(`JUDGE FAIL: ${m}`); process.exit(1); };

function runBim(args) {
  const r = spawnSync(bim, args, { encoding: "utf8", timeout: 60_000 });
  if (r.status !== 0) fail(`bim ${args.join(" ")} exited ${r.status}: ${r.stderr}`);
  return r.stdout;
}

// Reconstruct exact live {"schema": 3, "ops": [...]} JSON from doc.oplog.
function oplogToOpsJson(oplogPath) {
  const lines = fs.readFileSync(oplogPath, "utf8").split(/\r?\n/);
  const ops = [];
  for (const raw of lines) {
    const s = raw.trim();
    if (!s) continue;
    if (s.startsWith("{")) {
      const obj = JSON.parse(s);
      if (obj.key && obj.key.startsWith("_")) continue;
      ops.push(obj);
      continue;
    }
    const parts = s.split(/\s+/);
    if (parts[0] === "create") {
      ops.push({ op: "create", id: parts[1], kind: parts[2], props: {} });
    } else if (parts[0] === "set") {
      const [, id, key, ty, ...rest] = parts;
      if (key.startsWith("_")) continue;
      const valStr = rest.join(" ");
      let value;
      if (ty === "num") value = Number(valStr);
      else if (ty === "bool") value = valStr === "true";
      else if (ty === "ref") value = { ref: valStr };
      else if (ty === "text") value = valStr;
      else continue;
      ops.push({ op: "set", id, key, value });
    } else if (parts[0] === "delete") {
      ops.push({ op: "delete", id: parts[1] });
    }
  }
  return JSON.stringify({ schema: 3, ops });
}

const opsJson = oplogToOpsJson(path.join(house, "doc.oplog"));
const deg2rad = (d) => (d * Math.PI) / 180;

const HERO_EYE = [-11.5, -11.5, 7.2];
const HERO_TGT = [5.5, 4.3, 2.8];
const HERO_SZ = [640, 400];
const HERO_FOV_DEG = 45;
const HERO_SUN = [215, 38];

// Section box cutting horizontally through W_G_SOUTH / W_G_WEST cavity walls and SLAB_FIRST
const SEC_EYE = [5.5, -9.0, 6.2];
const SEC_TGT = [5.5, 1.5, 1.5];
const SEC_SZ = [640, 400];
const SEC_BOX = [[-2.0, -2.0, -1.0], [13.0, 12.0, 1.8]];

// 1. Native wgpu presentation renders
runBim([
  "render", house,
  "--eye", HERO_EYE.join(","),
  "--target", HERO_TGT.join(","),
  "--size", `${HERO_SZ[0]}x${HERO_SZ[1]}`,
  "--fov", String(HERO_FOV_DEG),
  "--sun", HERO_SUN.join(","),
  "--quality", "presentation",
  "--style", "realistic",
  "--no-ssao",
  "--out", path.join(tmp, "hero_native.png"),
]);
runBim([
  "render", house,
  "--eye", HERO_EYE.join(","),
  "--target", HERO_TGT.join(","),
  "--size", `${HERO_SZ[0]}x${HERO_SZ[1]}`,
  "--fov", String(HERO_FOV_DEG),
  "--sun", HERO_SUN.join(","),
  "--quality", "presentation",
  "--style", "realistic",
  "--out", path.join(tmp, "hero_native_ssao.png"),
]);
runBim([
  "render", house,
  "--eye", SEC_EYE.join(","),
  "--target", SEC_TGT.join(","),
  "--size", `${SEC_SZ[0]}x${SEC_SZ[1]}`,
  "--fov", String(HERO_FOV_DEG),
  "--sun", HERO_SUN.join(","),
  "--quality", "presentation",
  "--style", "realistic",
  "--section-box", `${SEC_BOX[0].join(",")},${SEC_BOX[1].join(",")}`,
  "--out", path.join(tmp, "sec_native.png"),
]);

// 2. Playwright WebGL2 parity renders
const { chromium } = await oracle("playwright-core");
const PAGE = fs.readFileSync(new URL("./page.html", import.meta.url), "utf8").replace("__IMPORTMAP__", importMap(ROOT));
const srv = await serve(ROOT, { overrides: { "/judges/T20.1/page.html": { type: "text/html; charset=utf-8", body: PAGE } } });
const base = `http://localhost:${srv.port}/judges/T20.1/page.html`;
const browser = await chromium.launch({ executablePath: CHROME, headless: true, args: CHROME_ARGS });
const errors = [];

try {
  const ctx = await browser.newContext({ viewport: { width: 800, height: 600 }, deviceScaleFactor: 1 });
  const page = await ctx.newPage();
  page.setDefaultTimeout(30_000);
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(base);
  await page.waitForFunction(() => window.__pageReady === true);

  await page.evaluate(async () => {
    const w = await import("bim-wasm");
    const exp = await w.default();
    window.__w = w;
    window.__mem = w.memory instanceof WebAssembly.Memory ? w.memory : exp.memory;
    window.__vpmod = await import("/packages/web-viewport/dist/index.js");
  });

  async function renderGL(size, eye, target, fovDeg, sun, opts, outName) {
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
      const vp = await window.__vpmod.createViewport(c, m, { backend: "webgl2" });
      window.__vp = vp;
      vp.setCamera(eye, target, fovRad);
      vp.setSun(sun[0], sun[1]);
      vp.setStyle(opts.style ?? "realistic");
      if (opts.sectionBox) vp.setSectionBox(opts.sectionBox[0], opts.sectionBox[1]);
      if (opts.quality) vp.setQuality(opts.quality);
      await window.__frames(4);
      if (opts.waitShadowMs) {
        await new Promise((r) => setTimeout(r, opts.waitShadowMs));
        await window.__frames(4);
      }
    }, [opsJson, size, eye, target, deg2rad(fovDeg), sun, opts]);
    const png = await page.locator("#gl").screenshot();
    fs.writeFileSync(path.join(tmp, outName), png);
  }

  await renderGL(HERO_SZ, HERO_EYE, HERO_TGT, HERO_FOV_DEG, HERO_SUN, { style: "realistic", quality: "presentation", waitShadowMs: 260 }, "hero_web_real.png");
  await renderGL(HERO_SZ, HERO_EYE, HERO_TGT, HERO_FOV_DEG, HERO_SUN, { style: "clay", quality: "presentation" }, "hero_web_clay.png");
  await renderGL(HERO_SZ, HERO_EYE, HERO_TGT, HERO_FOV_DEG, HERO_SUN, { style: "technical", quality: "presentation" }, "hero_web_tech.png");
  await renderGL(SEC_SZ, SEC_EYE, SEC_TGT, HERO_FOV_DEG, HERO_SUN, { style: "realistic", quality: "presentation", sectionBox: SEC_BOX, waitShadowMs: 260 }, "sec_web.png");

  if (errors.length) fail(`WebGL2 page errors: ${errors.slice(0, 3).join(" | ")}`);
  console.log("  [ok] native wgpu + Playwright WebGL2 parity renders captured");
} finally {
  await browser.close().catch(() => {});
  await srv.close();
}
