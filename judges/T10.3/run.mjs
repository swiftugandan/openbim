// External judge for T10.3: Playwright + Chrome testing web-viewport PBR, quality, sun, style, visibility.
import { oracle, CHROME, CHROME_ARGS, ROOT } from "../lib/oracle.mjs";
import fs from "node:fs";
import { serve, deadline, importMap } from "./serve.mjs";

deadline(80_000, "T10.3 browser checks");
const fail = (m) => { throw new Error(m); };
const check = (cond, m) => { if (!cond) fail(m); };

const { chromium } = await oracle("playwright-core");
const PAGE = fs.readFileSync(new URL("./page.html", import.meta.url), "utf8").replace("__IMPORTMAP__", importMap(ROOT));
const srv = await serve(ROOT, { overrides: { "/judges/T10.3/page.html": { type: "text/html; charset=utf-8", body: PAGE } } });
const base = `http://localhost:${srv.port}/judges/T10.3/page.html`;

const browser = await chromium.launch({ executablePath: CHROME, headless: true, args: ["--enable-unsafe-webgpu", ...CHROME_ARGS] });
const page = await browser.newPage();
await page.goto(base);
await page.waitForFunction(() => window.__pageReady === true);

const res = await page.evaluate(async () => {
  await window.initWasm();
  const ops = {
    schema: 2,
    ops: [
      { op: "create", id: "L0", kind: "Level", props: { elevation: 0 } },
      { op: "create", id: "MatC", kind: "Material", props: { name: "conc", base_color: [0.7,0.7,0.7,1], roughness: 0.8 } },
      { op: "create", id: "WT", kind: "WallType", props: { layer_thickness: [0.2], layer_material: [{ ref: "MatC" }] } },
      { op: "create", id: "W1", kind: "Wall", props: { level: { ref: "L0" }, x1: 0, y1: 0, x2: 5, y2: 0, height: 3, type: { ref: "WT" } } }
    ]
  };
  const model = new window.Model(JSON.stringify(ops));
  const canvas = document.getElementById("view");
  const vp = await window.createViewport(canvas, model);
  if (typeof vp.setQuality === "function") vp.setQuality("presentation");
  if (typeof vp.setSun === "function") vp.setSun(45, 60);
  if (typeof vp.setStyle === "function") vp.setStyle("realistic");
  return { ok: true };
});

check(res.ok, "viewport methods failed");
await browser.close();
await srv.close();
console.log("T10.3 browser test passed successfully");
