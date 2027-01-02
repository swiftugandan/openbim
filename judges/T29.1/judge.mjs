// T29.1 Node judge: verify bim-wasm schema 4 canonical instanced views, zero-copy views,
// absence of flat buffers, undo/redo, setPhase, spatialQuery, diagnostics, all 6 solve engines,
// routeSystem("all"), exportModel("gbxml" / "IFC4X3_ADD2" / "glb"), importIfc, and unified
// 1-to-N composeSheet returning Uint8Array (SVG/DXF/PDF w/ built-in and optional injected TTF).
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL, fileURLToPath } from "node:url";

const [bim, tmp] = process.argv.slice(2);
const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, "../..");
const PKG = path.resolve(ROOT, "packages/bim-wasm");
const fail = (msg) => { console.error(`JUDGE FAIL: ${msg}`); process.exit(1); };
setTimeout(() => fail("Node judge timed out after 90 s"), 90_000).unref();

function cli(args, okCodes = [0]) {
  const r = spawnSync(bim, args, { encoding: "utf8", timeout: 45_000 });
  if (!okCodes.includes(r.status)) fail(`bim ${args.join(" ")} exited ${r.status}: ${r.stderr}`);
  return r.stdout;
}

function close(a, b, where, rel = 1e-6) {
  if (typeof a === "number" && typeof b === "number") {
    if (Math.abs(a - b) <= rel * Math.max(1, Math.abs(a), Math.abs(b))) return;
    fail(`${where}: ${a} != ${b}`);
  }
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length !== b.length) fail(`${where}: length ${a.length} != ${b.length}`);
    a.forEach((x, i) => close(x, b[i], `${where}[${i}]`, rel));
    return;
  }
  if (a && b && typeof a === "object" && typeof b === "object") {
    const ka = Object.keys(a).sort(), kb = Object.keys(b).sort();
    if (JSON.stringify(ka) !== JSON.stringify(kb)) fail(`${where}: keys ${ka} != ${kb}`);
    for (const k of ka) close(a[k], b[k], `${where}.${k}`, rel);
    return;
  }
  if (a !== b) fail(`${where}: ${JSON.stringify(a)} != ${JSON.stringify(b)}`);
}

const CANONICAL_VIEWS = [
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
const FORBIDDEN_FLAT = [
  "positions",
  "normals",
  "indices",
  "triangleEntity",
  "triangleMaterial",
];

function checkZeroCopyAndNoFlat(model, memory, label) {
  if (!(memory instanceof WebAssembly.Memory)) fail(`${label}: memory is not WebAssembly.Memory`);
  for (const name of FORBIDDEN_FLAT) {
    if (typeof model[name] === "function") {
      fail(`${label}: forbidden flat world-space method ${name}() exposed`);
    }
  }
  for (const name of CANONICAL_VIEWS) {
    if (typeof model[name] !== "function") fail(`${label}: missing ${name}()`);
    const v = model[name]();
    if (!ArrayBuffer.isView(v)) fail(`${label}: ${name}() did not return typed array`);
    if (v.buffer !== memory.buffer) fail(`${label}: ${name}().buffer !== memory.buffer`);
  }
}

const fixtureObj = {
  schema: 4,
  ops: [
    { op: "create", id: "L0", kind: "Level", props: { elevation: 0, name: "Ground Floor" } },
    { op: "create", id: "L1", kind: "Level", props: { elevation: 3, name: "First Floor" } },
    { op: "create", id: "PH0", kind: "Phase", props: { name: "Existing", order: 0 } },
    { op: "create", id: "PH1", kind: "Phase", props: { name: "New Build", order: 1 } },
    { op: "create", id: "OPT_A", kind: "DesignOption", props: { name: "Option A", set: "Entry", is_primary: true } },
    { op: "create", id: "OPT_B", kind: "DesignOption", props: { name: "Option B", set: "Entry", is_primary: false } },
    { op: "create", id: "M_CONC", kind: "Material", props: { name: "concrete", base_color: "#9aa0a6", conductivity: 1.7, density: 2400, E: 3e10, G: 1.25e10, fy: 3e7, embodied_carbon: 0.14, cost_rate: 160 } },
    { op: "create", id: "M_INS", kind: "Material", props: { name: "insulation", base_color: "#e6d8a2", conductivity: 0.035, density: 35, embodied_carbon: 1.1, cost_rate: 28 } },
    { op: "create", id: "WT", kind: "WallType", props: { layer_thickness: [0.2, 0.1], layer_material: [{ ref: "M_CONC" }, { ref: "M_INS" }], layer_role: ["core", "insulation"] } },
    { op: "create", id: "W1", kind: "Wall", props: { level: { ref: "L0" }, x1: 0, y1: 0, x2: 6, y2: 0, height: 3, type: { ref: "WT" }, phase_created: { ref: "PH0" } } },
    { op: "create", id: "W2", kind: "Wall", props: { level: { ref: "L0" }, x1: 6, y1: 0, x2: 6, y2: 4, height: 3, type: { ref: "WT" }, phase_created: { ref: "PH0" } } },
    { op: "create", id: "W3", kind: "Wall", props: { level: { ref: "L0" }, x1: 6, y1: 4, x2: 0, y2: 4, height: 3, type: { ref: "WT" }, phase_created: { ref: "PH0" } } },
    { op: "create", id: "W4", kind: "Wall", props: { level: { ref: "L0" }, x1: 0, y1: 4, x2: 0, y2: 0, height: 3, type: { ref: "WT" }, phase_created: { ref: "PH0" } } },
    { op: "create", id: "W_OLD", kind: "Wall", props: { level: { ref: "L0" }, x1: 3, y1: 0.5, x2: 3, y2: 3.5, height: 3, type: { ref: "WT" }, phase_created: { ref: "PH0" }, phase_demolished: { ref: "PH1" } } },
    { op: "create", id: "W_OPTB", kind: "Wall", props: { level: { ref: "L0" }, x1: 1, y1: 2, x2: 2.5, y2: 2, height: 3, type: { ref: "WT" }, design_option: { ref: "OPT_B" } } },
    { op: "create", id: "D1", kind: "Opening", props: { host: { ref: "W1" }, kind: "door", offset: 2.5, sill: 0, width: 0.9, height: 2.1 } },
    { op: "create", id: "WIN1", kind: "Opening", props: { host: { ref: "W3" }, kind: "window", offset: 2.5, sill: 0.9, width: 1.4, height: 1.2 } },
    { op: "create", id: "SP1", kind: "Space", props: { level: { ref: "L0" }, x: 1.5, y: 2, name: "Office", use: "office" } },
    { op: "create", id: "S1", kind: "Slab", props: { level: { ref: "L1" }, boundary: [0, 0, 6, 0, 6, 4, 0, 4], thickness: 0.2 } },
    { op: "create", id: "C1", kind: "Column", props: { x: 1, y: 1, base: { ref: "L0" }, top: { ref: "L1" }, section_b: 0.25, section_h: 0.25, material: { ref: "M_CONC" } } },
    { op: "create", id: "C2", kind: "Column", props: { x: 5, y: 1, base: { ref: "L0" }, top: { ref: "L1" }, section_b: 0.25, section_h: 0.25, material: { ref: "M_CONC" } } },
    { op: "create", id: "SITE", kind: "Site", props: { name: "DemoSite", latitude: 51.5, longitude: -0.1, true_north_angle: 0.0, ground_elevation: 0.0 } },
    { op: "create", id: "T1", kind: "ScheduleTask", props: { wbs: "1.1", name: "Slab Pour", duration_days: 5, start_day: 0 } },
    { op: "create", id: "T2", kind: "ScheduleTask", props: { wbs: "1.2", name: "Fitout", duration_days: 10, start_day: 5, predecessors: [{ ref: "T1" }] } },
    { op: "create", id: "SYS_CW", kind: "MepSystem", props: { name: "CW", service: "cold_water", medium: "water", density: 998.2, viscosity: 0.001 } },
    { op: "create", id: "P1", kind: "Port", props: { system: { ref: "SYS_CW" }, x: 0.6, y: 1.0, z: 2.5, kind: "source", pressure: 300000 } },
    { op: "create", id: "P2", kind: "Port", props: { system: { ref: "SYS_CW" }, x: 5.2, y: 1.0, z: 2.5, kind: "sink", flow: 0.001 } },
    { op: "create", id: "SYS_HW", kind: "MepSystem", props: { name: "HW", service: "hot_water", medium: "water", density: 983.2, viscosity: 0.0005 } },
    { op: "create", id: "P3", kind: "Port", props: { system: { ref: "SYS_HW" }, x: 0.6, y: 3.0, z: 2.5, kind: "source", pressure: 300000 } },
    { op: "create", id: "P4", kind: "Port", props: { system: { ref: "SYS_HW" }, x: 5.2, y: 3.0, z: 2.5, kind: "sink", flow: 0.001 } },
  ],
};

const fixturePath = path.join(tmp, "fixture.json");
const fixture = JSON.stringify(fixtureObj);
fs.writeFileSync(fixturePath, fixture);

const proj = path.join(tmp, "proj");
cli(["init", proj]);
cli(["apply", proj, fixturePath]);

// Load pkg-node
const nodeMod = await import(pathToFileURL(path.join(PKG, "pkg-node/bim_wasm.js")).href);
const Model = nodeMod.Model ?? nodeMod.default?.Model;
const memory = nodeMod.memory ?? nodeMod.default?.memory;
if (typeof Model?.fromOps !== "function") fail("pkg-node missing Model.fromOps");

const model = Model.fromOps(fixture);
checkZeroCopyAndNoFlat(model, memory, "pkg-node");

// Check canonical family deduplication (C1 and C2 share a family mesh!)
const nInstances = model.instanceMesh().length;
const nFamilies = model.familyRanges().length / 4;
if (!(nFamilies < nInstances)) {
  fail(`expected family deduplication (${nFamilies} families < ${nInstances} instances)`);
}

// Hash parity
const h0 = model.hash();
if (h0 !== cli(["hash", proj]).trim()) fail(`initial hash ${h0} != CLI hash`);

// All 6 solve engines match CLI exactly.
for (const trade of ["arch", "struct", "mep", "energy", "carbon", "cost_schedule"]) {
  let wasmSolve;
  try {
    wasmSolve = JSON.parse(model.solve(trade));
  } catch (e) {
    fail(`model.solve("${trade}") threw: ${e}`);
  }
  const cliSolve = JSON.parse(cli(["solve", proj, "--trade", trade, "--json"]));
  close(wasmSolve, cliSolve, `solve("${trade}")`);
}

// diagnostics() parity
const wasmDiag = JSON.parse(model.diagnostics());
const cliDiag = JSON.parse(cli(["diagnostics", proj, "--json"]));
close(wasmDiag, cliDiag, "diagnostics()");

// undo() / redo() parity with CLI (and empty-stack throws)
let undoThrew = false;
try { model.undo(); } catch { undoThrew = true; }
if (!undoThrew) fail("undo() on empty stack must throw");

const editPath = path.join(tmp, "edit.json");
const editStr = JSON.stringify({ schema: 4, ops: [{ op: "set", id: "W1", key: "height", value: 3.4 }] });
fs.writeFileSync(editPath, editStr);
const g0 = model.generation();
model.apply(editStr);
cli(["apply", proj, editPath]);
const h1 = model.hash();
if (h1 === h0) fail("apply did not change hash");
if (h1 !== cli(["hash", proj]).trim()) fail("hash after apply != CLI");

const g1 = model.generation();
model.undo();
cli(["undo", proj]);
if (model.generation() <= g1) fail("undo() did not bump generation()");
if (model.hash() !== h0) fail(`undo() hash ${model.hash()} != ${h0}`);
if (model.hash() !== cli(["hash", proj]).trim()) fail("undo() hash != CLI undo hash");
checkZeroCopyAndNoFlat(model, memory, "after undo");

const g2 = model.generation();
model.redo();
cli(["redo", proj]);
if (model.generation() <= g2) fail("redo() did not bump generation()");
if (model.hash() !== h1) fail(`redo() hash ${model.hash()} != ${h1}`);
if (model.hash() !== cli(["hash", proj]).trim()) fail("redo() hash != CLI redo hash");

let redoThrew = false;
try { model.redo(); } catch { redoThrew = true; }
if (!redoThrew) fail("redo() on empty stack must throw");

// Undo back to clean fixture state
model.undo();
cli(["undo", proj]);
if (model.hash() !== h0) fail("second undo did not return to h0");

// setPhase(phaseId, optionId)
const visibleEntityNames = () => {
  const names = new Set();
  const ie = model.instanceEntity();
  for (let i = 0; i < ie.length; i++) names.add(model.entityName(ie[i]));
  return names;
};
const flagsByName = () => {
  const out = new Map();
  const ef = model.entityFlags();
  for (let i = 0; i < ef.length; i++) out.set(model.entityName(i), ef[i]);
  return out;
};
model.setPhase("PH1", null);
checkZeroCopyAndNoFlat(model, memory, "after setPhase(PH1, null)");
const ph1Flags = flagsByName();
if (((ph1Flags.get("W_OLD") ?? 0) & 2) !== 2) {
  fail(`expected W_OLD to have PhaseDemolished flag bit 1 in PH1, got ${ph1Flags.get("W_OLD")}`);
}
if (visibleEntityNames().has("W_OPTB")) {
  fail("non-primary design option W_OPTB should be hidden when optionId=null");
}
model.setPhase("PH1", "OPT_B");
if (!visibleEntityNames().has("W_OPTB")) {
  fail("W_OPTB should be visible when optionId='OPT_B'");
}
model.setPhase(null, null);

// spatialQuery (all 4 modes)
const sqWithin = JSON.parse(model.spatialQuery(JSON.stringify({ kind: "within", min: [-1, -1, -1], max: [7, 0.4, 4] })));
if (!sqWithin.hits.some((h) => h.entity === "W1")) fail("spatialQuery within box did not hit W1");

const sqWithinSphere = JSON.parse(model.spatialQuery(JSON.stringify({ kind: "within", point: [1, 1, 1.5], radius: 0.3 })));
if (!sqWithinSphere.hits.some((h) => h.entity === "C1")) fail("spatialQuery within sphere did not hit C1");

const sqNearest = JSON.parse(model.spatialQuery(JSON.stringify({ kind: "nearest", point: [5.05, 1.0, 1.5], k: 1 })));
if (sqNearest.hits[0]?.entity !== "C2") fail(`spatialQuery nearest expected C2, got ${JSON.stringify(sqNearest)}`);

const sqRay = JSON.parse(model.spatialQuery(JSON.stringify({ kind: "raycast", origin: [1, -2, 1.5], direction: [0, 1, 0] })));
if (sqRay.hits[0]?.entity !== "W1") fail(`spatialQuery raycast expected W1, got ${JSON.stringify(sqRay)}`);

const sqClear = JSON.parse(model.spatialQuery(JSON.stringify({ kind: "clearance", entity: "C1", radius: 6.0 })));
if (!Array.isArray(sqClear.hits) || sqClear.hits.length === 0) fail("spatialQuery clearance returned no hits");

let sqBadThrew = false;
try { model.spatialQuery(JSON.stringify({ kind: "bogus" })); } catch { sqBadThrew = true; }
if (!sqBadThrew) fail("spatialQuery unknown kind must throw");

// routeSystem("all") parity with CLI (dry_run and commit + undo!)
const wasmRouteDry = JSON.parse(model.routeSystem("all", JSON.stringify({ dry_run: true })));
const cliRouteDry = JSON.parse(cli(["route", proj, "--all", "--dry-run", "--json"]));
close(wasmRouteDry, cliRouteDry, 'routeSystem("all", dry_run)');
if (model.hash() !== h0) fail("dry_run routeSystem mutated hash");

const wasmRouteCommit = JSON.parse(model.routeSystem("all"));
const cliRouteCommit = JSON.parse(cli(["route", proj, "--all", "--json"]));
close(wasmRouteCommit, cliRouteCommit, 'routeSystem("all")');
if (model.hash() !== cli(["hash", proj]).trim()) fail('hash after routeSystem("all") != CLI');
model.undo();
cli(["undo", proj]);
if (model.hash() !== h0) fail('undo after routeSystem("all") did not restore h0');

// exportModel("gbxml" / "ifc" / "IFC4X3_ADD2" / "ifcjson" / "gltf" / "glb_base64") + exportGlb()
const gbxml = model.exportModel("gbxml");
if (!gbxml.includes("<gbXML") || !gbxml.includes("</gbXML>")) fail("exportModel('gbxml') invalid XML");
const cliGbxmlPath = path.join(tmp, "out.gbxml");
cli(["export", proj, "--format", "gbxml", "--out", cliGbxmlPath]);
const cliGbxml = fs.readFileSync(cliGbxmlPath, "utf8");
if (!cliGbxml.includes("<gbXML") || gbxml.split("<Space ").length !== cliGbxml.split("<Space ").length) {
  fail("exportModel('gbxml') Space count differs from CLI gbXML export");
}

const ifc = model.exportModel("IFC4X3_ADD2");
if (!ifc.includes("FILE_SCHEMA(('IFC4X3_ADD2'));")) fail("exportModel('IFC4X3_ADD2') missing schema");
const ifcJson = JSON.parse(model.exportModel("ifcjson"));
if (ifcJson.schemaIdentifier !== "IFC4X3_ADD2") fail("exportModel('ifcjson') missing schemaIdentifier");
const glbBytes = model.exportGlb();
if (!(glbBytes instanceof Uint8Array) || Buffer.from(glbBytes.subarray(0, 4)).toString("ascii") !== "glTF") {
  fail("exportGlb() did not return valid GLB Uint8Array");
}

// importIfc() round-trip on IFC4X3_ADD2 bytes
const fresh = Model.fromOps(JSON.stringify({ schema: 4, ops: [] }));
const impRes = JSON.parse(fresh.importIfc(Buffer.from(ifc, "utf8"), "ifc"));
if (!(impRes.count > 0)) fail("importIfc returned 0 imported entities");
if (fresh.instanceMesh().length === 0) fail("importIfc produced no renderable geometry");

// Unified composeSheet(specJson, format, fonts?) -> Uint8Array (1-to-N sheets + font injection)
const sheetSetSpec = {
  sheets: [
    { size: "A3", viewports: [{ view: "plan:L0@1.2,auto_dims=on", scale: "auto", x: 15, y: 120, w: 180, h: 140 }], title: { project: "T29.1", number: "A101", scale: "AUTO" } },
    { size: "A3", viewports: [{ view: "elevation:s,auto_dims=on", scale: "auto", x: 15, y: 120, w: 180, h: 140 }], title: { project: "T29.1", number: "A201", scale: "AUTO" } },
  ],
};
const sheetSpecJson = JSON.stringify(sheetSetSpec);
const sheetSpecPath = path.join(tmp, "set.json");
fs.writeFileSync(sheetSpecPath, sheetSpecJson);

const svgBytes = model.composeSheet(sheetSpecJson, "svg");
if (!(svgBytes instanceof Uint8Array)) fail("composeSheet('svg') must return Uint8Array");
const svgText = Buffer.from(svgBytes).toString("utf8");
const cliSvgPath = path.join(tmp, "set.svg");
cli(["sheet", proj, sheetSpecPath, "--format", "svg", "--out", cliSvgPath]);
if (svgText.trim() !== fs.readFileSync(cliSvgPath, "utf8").trim()) {
  fail("composeSheet('svg') differs from bim sheet --format svg");
}
if (!svgText.includes('data-sheet-count="2"')) fail("multi-sheet SVG missing data-sheet-count=2");

const dxfBytes = model.composeSheet(sheetSpecJson, "dxf");
if (!(dxfBytes instanceof Uint8Array)) fail("composeSheet('dxf') must return Uint8Array");
const dxfText = Buffer.from(dxfBytes).toString("utf8");
if (!dxfText.includes("*Paper_Space0") || !dxfText.includes("A201")) {
  fail("multi-sheet DXF missing paper space or A201");
}

const pdfBytes = model.composeSheet(sheetSpecJson, "pdf");
if (!(pdfBytes instanceof Uint8Array)) fail("composeSheet('pdf') must return Uint8Array");
const pdfText = Buffer.from(pdfBytes).toString("latin1");
if (!pdfText.startsWith("%PDF-1.7\n") || !pdfText.includes("/Count 2") || !pdfText.includes("/Outlines ") || !pdfText.includes("/Subtype /CIDFontType2")) {
  fail("multi-sheet PDF missing PDF-1.7 /Count 2 /Outlines /CIDFontType2");
}

// Optional injected font test (find a system TTF/OTF if available).
const candidateFonts = [
  "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
  "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
  "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
];
const foundFont = candidateFonts.find((p) => fs.existsSync(p));
if (foundFont) {
  const fontBuf = new Uint8Array(fs.readFileSync(foundFont));
  const pdfWithFont = model.composeSheet(sheetSpecJson, "pdf", [fontBuf]);
  if (!(pdfWithFont instanceof Uint8Array) || !Buffer.from(pdfWithFont).toString("latin1").startsWith("%PDF-1.7\n")) {
    fail("composeSheet('pdf', [font]) failed with valid TTF");
  }
}
let badFontThrew = false;
try { model.composeSheet(sheetSpecJson, "pdf", [new Uint8Array([1, 2, 3, 4])]); } catch { badFontThrew = true; }
if (!badFontThrew) fail("composeSheet('pdf', [corruptFont]) must throw");

// Verify pkg-web parity
const webMod = await import(pathToFileURL(path.join(PKG, "pkg-web/bim_wasm.js")).href);
const WebModel = webMod.Model ?? webMod.default?.Model;
const webMem = webMod.memory ?? webMod.default?.memory;
const wm = WebModel.fromOps(fixture);
checkZeroCopyAndNoFlat(wm, webMem, "pkg-web");
if (wm.hash() !== h0) fail("pkg-web hash != pkg-node hash");

console.log(`T29.1 Node judge: passed (families=${nFamilies}/${nInstances}, font=${foundFont ? path.basename(foundFont) : "builtin-only"})`);
