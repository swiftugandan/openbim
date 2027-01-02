// External judge for T10.1: bim-wasm `Model` material views (zero-copy) and setVisibility() masking,
// against both wasm-pack builds (pkg-node and pkg-web). Usage: node check.mjs
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL, fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const PKG = path.resolve(HERE, "../../packages/bim-wasm");
const fail = (msg) => { console.error(`JUDGE FAIL: ${msg}`); process.exit(1); };
setTimeout(() => fail("timed out after 120 s"), 120_000).unref();

const ref = (id) => ({ ref: id });
const mk = (id, kind, props) => ({ op: "create", id, kind, props });
const FIXTURE = { schema: 3, ops: [
  mk("L1", "Level", { elevation: 0 }), mk("L2", "Level", { elevation: 3 }),
  mk("MB", "Material", { name: "brick", base_color: "#a0522d", conductivity: 0.7 }),
  mk("MI", "Material", { name: "ins", base_color: "#e8d26a", conductivity: 0.04 }),
  mk("MG", "Material", { name: "glass", base_color: "#a8d8ff", transmission: 0.7, roughness: 0.05 }),
  mk("MS", "Material", { name: "steel", base_color: "#808890", metallic: 1.0, roughness: 0.3, E: 2.1e11, fy: 3.55e8 }),
  mk("WT", "WallType", { layer_thickness: [0.1, 0.1], layer_material: [ref("MB"), ref("MI")] }),
  mk("W1", "Wall", { level: ref("L1"), x1: 0, y1: 0, x2: 6, y2: 0, height: 3, type: ref("WT") }),
  mk("N1", "Opening", { host: ref("W1"), kind: "window", offset: 2, sill: 0.9, width: 1.2, height: 1.2, glass_material: ref("MG") }),
  mk("D1", "Opening", { host: ref("W1"), kind: "door", offset: 0.5, sill: 0, width: 0.9, height: 2.1 }),
  mk("W2", "Wall", { level: ref("L2"), x1: 0, y1: 0, x2: 6, y2: 0, height: 3, type: ref("WT") }),
  mk("C1", "Column", { x: 3, y: 3, base: ref("L1"), top: ref("L2"), section_b: 0.3, section_h: 0.3, material: ref("MS") }),
] };
const EXTRA = { schema: 3, ops: [mk("W3", "Wall", { level: ref("L1"), x1: 0, y1: 5, x2: 6, y2: 5, height: 3, type: ref("WT") })] };
const STRIDE = 12; // base RGBA, roughness, metallic, transmission, hatch, texture_id, texture_scale, pad, pad (spec/web.md)

async function loadPkg(dir, label) {
  const pj = path.join(dir, "package.json");
  if (!fs.existsSync(pj)) fail(`${label}: ${pj} missing`);
  const meta = JSON.parse(fs.readFileSync(pj, "utf8"));
  const entry = meta.module ?? meta.main;
  if (!entry || !fs.existsSync(path.join(dir, entry))) fail(`${label}: package.json entry ${entry} missing`);
  let mod;
  try { mod = await import(pathToFileURL(path.join(dir, entry)).href); } catch (e) { fail(`${label}: cannot import ${entry}: ${e.message}`); }
  const pick = (k) => mod[k] ?? mod.default?.[k];
  return { Model: pick("Model"), memory: () => pick("memory") };
}

function views(model, memory, label) {
  const tm = model.triangleMaterial?.(), mt = model.materials?.();
  if (!(tm instanceof Uint32Array)) fail(`${label}: triangleMaterial() is not a Uint32Array`);
  if (!(mt instanceof Float32Array)) fail(`${label}: materials() is not a Float32Array`);
  if (!(memory instanceof WebAssembly.Memory)) fail(`${label}: exported memory is not a WebAssembly.Memory`);
  for (const [n, v] of [["triangleMaterial", tm], ["materials", mt]]) {
    if (v.buffer !== memory.buffer) fail(`${label}: ${n}().buffer !== memory.buffer (copied, not a zero-copy view)`);
  }
  return { tm, mt };
}

function consistency(model, memory, label) {
  const { tm, mt } = views(model, memory, label);
  const tris = model.indices().length / 3;
  if (tm.length !== tris) fail(`${label}: triangleMaterial().length ${tm.length} != indices().length/3 ${tris}`);
  if (model.triangleEntity().length !== tris) fail(`${label}: triangleEntity().length != triangle count`);
  if (mt.length % STRIDE !== 0 || mt.length === 0) fail(`${label}: materials().length ${mt.length} is not a positive multiple of ${STRIDE}`);
  const nMat = mt.length / STRIDE;
  const used = new Set();
  for (let i = 0; i < tm.length; i++) { if (tm[i] >= nMat) fail(`${label}: triangleMaterial[${i}] = ${tm[i]} >= ${nMat} materials`); used.add(tm[i]); }
  for (let m = 0; m < nMat; m++) {
    for (const k of [0, 1, 2, 3, 4, 5, 6]) {
      const x = mt[m * STRIDE + k];
      if (!Number.isFinite(x) || x < -1e-6 || x > 1 + 1e-6) fail(`${label}: materials()[${m}] field ${k} = ${x} outside [0,1]`);
    }
  }
  return { tris, nMat, used, tm, mt };
}

function entityMaterials(model, tm, name) {
  const te = model.triangleEntity();
  const s = new Set();
  for (let i = 0; i < te.length; i++) if (model.entityName(te[i]) === name) s.add(tm[i]);
  return s;
}
const metric = (model) => [model.indices().length / 3, model.instances().length / 16];

async function run(dir, label) {
  const { Model, memory } = await loadPkg(dir, label);
  if (typeof Model?.fromOps !== "function") fail(`${label}: no Model.fromOps`);
  const model = Model.fromOps(JSON.stringify(FIXTURE));
  const mem = memory();
  let c = consistency(model, mem, `${label} fromOps`);
  if (c.used.size < 4) fail(`${label}: fixture uses ${c.used.size} distinct material ids, want >= 4 (brick/insulation skin, glass, steel, default)`);
  const glass = [...c.used].filter((m) => c.mt[m * STRIDE + 6] > 0.5);
  if (glass.length < 1) fail(`${label}: no used material has transmission > 0.5 (MG glass)`);
  const nm = entityMaterials(model, c.tm, "N1");
  if (nm.size < 2) fail(`${label}: window N1 must span >= 2 material ids (frame + glazing), got ${[...nm]}`);
  if (![...nm].some((m) => glass.includes(m))) fail(`${label}: window N1 has no transmissive glazing material`);
  const steel = [...entityMaterials(model, c.tm, "C1")];
  if (steel.length !== 1 || Math.abs(c.mt[steel[0] * STRIDE + 5] - 1) > 1e-6) fail(`${label}: column C1 should use the single metallic steel material`);

  // after an apply the views must be refreshed and still alias wasm memory
  const g0 = model.generation();
  model.apply(JSON.stringify(EXTRA));
  if (model.generation() <= g0) fail(`${label}: generation did not bump on apply`);
  const c2 = consistency(model, memory(), `${label} after apply`);
  if (c2.tris <= c.tris) fail(`${label}: triangle count did not grow after adding a wall`);

  // visibility masking
  const base = metric(model);
  const changed = (a, b) => a[0] !== b[0] || a[1] !== b[1];
  model.setVisibility(JSON.stringify({ hideKinds: ["Opening"] }));
  const hk = metric(model);
  if (!changed(base, hk)) fail(`${label}: setVisibility({hideKinds:["Opening"]}) changed neither triangle nor instance counts`);
  consistency(model, memory(), `${label} hideKinds`);
  for (let i = 0; i < model.triangleEntity().length; i++) {
    const nme = model.entityName(model.triangleEntity()[i]);
    if (nme === "N1" || nme === "D1") fail(`${label}: hidden Opening ${nme} still has visible triangles`);
  }
  model.setVisibility(JSON.stringify({ hideLevels: ["L2"] }));
  const hl = metric(model);
  if (!changed(base, hl)) fail(`${label}: setVisibility({hideLevels:["L2"]}) changed nothing`);
  for (let i = 0; i < model.triangleEntity().length; i++) if (model.entityName(model.triangleEntity()[i]) === "W2") fail(`${label}: hidden level L2 still shows W2`);
  model.setVisibility(JSON.stringify({ disciplines: ["struct"] }));
  const ds = metric(model);
  if (!(ds[0] < base[0])) fail(`${label}: disciplines:["struct"] should leave only the column (fewer triangles than ${base[0]}), got ${ds[0]}`);
  for (let i = 0; i < model.triangleEntity().length; i++) if (model.entityName(model.triangleEntity()[i]) !== "C1") fail(`${label}: discipline filter left non-struct entity visible`);
  model.setVisibility("{}");
  const back = metric(model);
  if (changed(base, back)) fail(`${label}: setVisibility("{}") did not restore ${base}, got ${back}`);
  consistency(model, memory(), `${label} restored`);
  let threw = false;
  try { model.setVisibility("{not json"); } catch { threw = true; }
  if (!threw) fail(`${label}: setVisibility(invalid json) should throw`);
}

await run(path.join(PKG, "pkg-node"), "pkg-node");
await run(path.join(PKG, "pkg-web"), "pkg-web");
console.log("T10.1 wasm check: ok");
