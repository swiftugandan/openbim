// External judge for T28.2: verifies all 18 bim-mcp tools, resources (incl. bim://doc/diagnostics),
// error shapes (isError: true), strict schema rejection + diagnostic delta in propose_transaction,
// and exact Datalog rows for all 7 new relations over stdio via @modelcontextprotocol/sdk.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { oracle } from "../lib/oracle.mjs";

const [bim, bimMcp, tmp] = process.argv.slice(2);
let transport = null;
const fail = (msg) => {
  console.error(`JUDGE FAIL: ${msg}`);
  if (transport?.pid) { try { process.kill(transport.pid, "SIGKILL"); } catch {} }
  process.exit(1);
};
const assert = (cond, msg) => { if (!cond) fail(msg); };
setTimeout(() => fail("timed out after 90 s"), 90_000).unref();

const { Client } = await oracle("@modelcontextprotocol/sdk/client/index.js");
const { StdioClientTransport } = await oracle("@modelcontextprotocol/sdk/client/stdio.js");
const AjvMod = await oracle("ajv");
const Ajv = AjvMod.Ajv ?? AjvMod.default;
const ajv = new Ajv({ strict: false });

function cli(args, okCodes = [0]) {
  const r = spawnSync(bim, args, { encoding: "utf8", timeout: 30_000 });
  if (!okCodes.includes(r.status)) fail(`bim ${args.join(" ")} exited ${r.status}: ${r.stderr}`);
  return r.stdout;
}

// ---------- fixture project ----------
const dir = path.join(tmp, "proj");
const subDir = path.join(dir, "sub");
cli(["init", dir]);
cli(["init", subDir]);

const subOps = path.join(tmp, "sub.ops.json");
fs.writeFileSync(subOps, JSON.stringify({
  schema: 4,
  ops: [
    { op: "create", id: "SL0", kind: "Level", props: { elevation: 0 } },
    { op: "create", id: "SL1", kind: "Level", props: { elevation: 3 } },
    { op: "create", id: "SMC", kind: "Material", props: { name: "concrete", density: 2400, E: 30e9, G: 12.5e9, fy: 400e6, fc: 30e6 } },
    { op: "create", id: "C_SUB", kind: "Column", props: { x: 12, y: 2, base: { ref: "SL0" }, top: { ref: "SL1" }, section_b: 0.4, section_h: 0.4, material: { ref: "SMC" } } },
  ],
}));
cli(["apply", subDir, subOps]);

const catDir = path.join(dir, "catalogs", "demo");
fs.mkdirSync(catDir, { recursive: true });
fs.writeFileSync(path.join(catDir, "catalog.json"), JSON.stringify({
  catalog: "demo",
  version: "1.0.0",
  manufacturer: "DemoCorp",
  products: [
    {
      sku: "CHAIR1",
      category: "furniture",
      name: "Oak Chair",
      props: { size: [0.5, 0.5, 0.85], colour: "#885522", roughness: 0.6 },
    },
  ],
}));

const opsFile = path.join(tmp, "main.ops.json");
fs.writeFileSync(opsFile, JSON.stringify({
  schema: 4,
  ops: [
    { op: "create", id: "SITE", kind: "Site", props: { name: "Main", latitude: 51.5, longitude: -0.1, true_north_angle: 15 } },
    { op: "create", id: "L0", kind: "Level", props: { elevation: 0 } },
    { op: "create", id: "L1", kind: "Level", props: { elevation: 3 } },
    { op: "create", id: "P_EXIST", kind: "Phase", props: { name: "Existing", order: 0 } },
    { op: "create", id: "P_NEW", kind: "Phase", props: { name: "New", order: 1 } },
    { op: "create", id: "OPT_A", kind: "DesignOption", props: { name: "OptA", set: "Scheme", is_primary: true } },
    { op: "create", id: "OPT_B", kind: "DesignOption", props: { name: "OptB", set: "Scheme", is_primary: false } },
    { op: "create", id: "T1", kind: "ScheduleTask", props: { wbs: "1.1", name: "Core", start_day: 0, duration_days: 10 } },
    { op: "create", id: "MC", kind: "Material", props: { name: "concrete", density: 2400, E: 30e9, G: 12.5e9, fy: 400e6, fc: 30e6, conductivity: 1.4, cost_rate: 120, embodied_carbon: 0.15 } },
    { op: "create", id: "WT1", kind: "WallType", props: { layer_thickness: [0.2], layer_material: [{ ref: "MC" }], layer_role: ["core"] } },
    // Enclosed 6x6 room on L0
    { op: "create", id: "W1", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT1" }, x1: 0, y1: 0, x2: 6, y2: 0, height: 3, phase_created: { ref: "P_EXIST" }, wbs_task: { ref: "T1" } } },
    { op: "create", id: "W2", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT1" }, x1: 6, y1: 0, x2: 6, y2: 6, height: 3, phase_created: { ref: "P_EXIST" }, phase_demolished: { ref: "P_NEW" } } },
    { op: "create", id: "W3", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT1" }, x1: 6, y1: 6, x2: 0, y2: 6, height: 3 } },
    { op: "create", id: "W4", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT1" }, x1: 0, y1: 6, x2: 0, y2: 0, height: 3 } },
    { op: "create", id: "D1", kind: "Opening", props: { host: { ref: "W1" }, kind: "door", offset: 1, sill: 0, width: 0.8, height: 2.1 } },
    { op: "create", id: "W_OPTA", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT1" }, x1: 8, y1: 0, x2: 10, y2: 0, height: 3, design_option: { ref: "OPT_A" } } },
    { op: "create", id: "W_OPTB", kind: "Wall", props: { level: { ref: "L0" }, type: { ref: "WT1" }, x1: 8, y1: 4, x2: 10, y2: 4, height: 3, design_option: { ref: "OPT_B" } } },
    // Slab + Columns + AreaLoad for slab FEM & punching shear
    { op: "create", id: "C1", kind: "Column", props: { x: 0, y: 0, base: { ref: "L0" }, top: { ref: "L1" }, section_b: 0.3, section_h: 0.3, material: { ref: "MC" } } },
    { op: "create", id: "C2", kind: "Column", props: { x: 6, y: 0, base: { ref: "L0" }, top: { ref: "L1" }, section_b: 0.3, section_h: 0.3, material: { ref: "MC" } } },
    { op: "create", id: "C3", kind: "Column", props: { x: 6, y: 6, base: { ref: "L0" }, top: { ref: "L1" }, section_b: 0.3, section_h: 0.3, material: { ref: "MC" } } },
    { op: "create", id: "C4", kind: "Column", props: { x: 0, y: 6, base: { ref: "L0" }, top: { ref: "L1" }, section_b: 0.3, section_h: 0.3, material: { ref: "MC" } } },
    { op: "create", id: "S1", kind: "Slab", props: { level: { ref: "L1" }, boundary: [0, 0, 6, 0, 6, 6, 0, 6], thickness: 0.2, material: { ref: "MC" } } },
    { op: "create", id: "AL1", kind: "AreaLoad", props: { host: { ref: "S1" }, pressure: 5000, case: "live" } },
    { op: "create", id: "CH1", kind: "Chimney", props: { level: { ref: "L0" }, x: 3, y: 3, width: 0.6, depth: 0.6, height: 5, material: { ref: "MC" } } },
    // Dangling level ref -> GeometryDiagnostic
    { op: "create", id: "W_BAD", kind: "Wall", props: { level: { ref: "GONE_LEVEL" }, type: { ref: "WT1" }, x1: 0, y1: 10, x2: 3, y2: 10, height: 3 } },
    // Assembly
    { op: "create", id: "ASM_DEF", kind: "AssemblyDefinition", props: { name: "CoreAsm", members: [{ ref: "W1" }] } },
    { op: "create", id: "ASM_1", kind: "AssemblyInstance", props: { definition: { ref: "ASM_DEF" }, level: { ref: "L0" }, transform: [1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1] } },
    // Electrical panelboard + circuit
    { op: "create", id: "EL1", kind: "MepSystem", props: { name: "Power", service: "electrical", medium: "electricity" } },
    { op: "create", id: "PNL_A", kind: "Panelboard", props: { system: { ref: "EL1" }, level: { ref: "L0" }, x: 1, y: 1, z: 1.5, voltage: 230, max_amps: 100 } },
    { op: "create", id: "CKT_1", kind: "Circuit", props: { panel: { ref: "PNL_A" }, voltage: 230, loads: [], load_watts: [], conductor_area: 2.5e-6, resistivity: 1.72e-8, length: 12 } },
    // Water MEP system for routing
    { op: "create", id: "CW", kind: "MepSystem", props: { name: "CW", service: "cold_water", medium: "water", density: 998.2, viscosity: 0.001 } },
    { op: "create", id: "CW_S", kind: "Port", props: { system: { ref: "CW" }, x: 0.5, y: 2.0, z: 1.2, kind: "source", pressure: 300000 } },
    { op: "create", id: "CW_K", kind: "Port", props: { system: { ref: "CW" }, x: 5.0, y: 2.0, z: 1.2, kind: "sink", flow: 0.001 } },
    // Active ModelLink
    { op: "create", id: "LINK_S", kind: "ModelLink", props: { path: "sub", discipline: "struct", active: true } },
    // Space for gbXML
    { op: "create", id: "SP1", kind: "Space", props: { level: { ref: "L0" }, name: "Room 1", x: 3.0, y: 3.0 } },
    // Colliding columns for clash_matrix (active only in P_NEW)
    { op: "create", id: "CL_A", kind: "Column", props: { x: 20, y: 0, base: { ref: "L0" }, top: { ref: "L1" }, section_b: 0.5, section_h: 0.5, material: { ref: "MC" }, phase_created: { ref: "P_NEW" } } },
    { op: "create", id: "CL_B", kind: "Column", props: { x: 20.2, y: 0, base: { ref: "L0" }, top: { ref: "L1" }, section_b: 0.5, section_h: 0.5, material: { ref: "MC" }, phase_created: { ref: "P_NEW" } } },
  ],
}));
cli(["apply", dir, opsFile]);

// ---------- connect via @modelcontextprotocol/sdk ----------
transport = new StdioClientTransport({ command: bimMcp, args: [dir], stderr: "pipe" });
let stderr = "";
transport.stderr?.on("data", (d) => { stderr += d; });
const client = new Client({ name: "t28-2-judge", version: "1.0.0" });
const T = { timeout: 30_000 };
await client.connect(transport, T);

const textOf = (res) => (res.content ?? []).filter((c) => c.type === "text").map((c) => c.text);
async function call(name, args, expectError = false) {
  const res = await client.callTool({ name, arguments: args }, undefined, T);
  if (expectError) {
    assert(res.isError === true, `${name}(${JSON.stringify(args)}) expected isError: true, got ${JSON.stringify(res)}`);
    return res;
  }
  assert(!res.isError, `${name}(${JSON.stringify(args)}) returned isError: ${textOf(res).join(" ")}`);
  assert(res.structuredContent && typeof res.structuredContent === "object", `${name} missing structuredContent`);
  assert(textOf(res).length > 0, `${name} missing text content`);
  return res.structuredContent;
}

try {
  // 1. Verify exact 18 tools & valid JSON schemas
  const { tools } = await client.listTools(undefined, T);
  const expectedTools = [
    "query", "get_entity", "propose_transaction", "commit_transaction",
    "render_view", "compose_sheet", "route_mep", "clash_matrix",
    "structural_utilization", "validate", "geometry_diagnostics", "solve_trade",
    "catalog_list", "catalog_use", "sketch", "export_model",
    "bcf_issue", "spatial_query",
  ];
  const gotTools = tools.map((t) => t.name).sort();
  assert(tools.length === 18, `expected 18 tools, got ${tools.length}: ${gotTools}`);
  assert(JSON.stringify(gotTools) === JSON.stringify([...expectedTools].sort()), `tool mismatch: ${gotTools}`);
  for (const t of tools) {
    ajv.compile(t.inputSchema);
  }

  // 2. Verify resources including bim://doc/diagnostics
  const { resources } = await client.listResources(undefined, T);
  const uris = resources.map((r) => r.uri);
  for (const u of ["bim://doc/hash", "bim://doc/entities", "bim://doc/diagnostics", "bim://clash/matrix"]) {
    assert(uris.includes(u), `resources/list missing ${u}`);
  }
  const diagRes = await client.readResource({ uri: "bim://doc/diagnostics" }, T);
  const diagJson = JSON.parse(diagRes.contents[0].text);
  assert(diagJson.diagnostics.some((d) => d.entity === "W_BAD" && d.code === "geom.dangling_ref"),
    `bim://doc/diagnostics missing W_BAD diagnostic: ${JSON.stringify(diagJson)}`);
  const hash0 = (await client.readResource({ uri: "bim://doc/hash" }, T)).contents[0].text;
  assert(/^[0-9a-f]{16}$/.test(hash0), `bad hash: ${hash0}`);

  // 3. Verify all 7 new Datalog relations return exact rows
  const qRows = async (atom) => (await call("query", { program: "", query: atom })).rows;
  assert(JSON.stringify(await qRows("diagnostic(E, C)")) === JSON.stringify([["W_BAD", "geom.dangling_ref"]]),
    "diagnostic rows mismatch");
  assert(JSON.stringify(await qRows("penetrates(P, H)")) === JSON.stringify([["CH1", "S1"]]),
    "penetrates rows mismatch");
  assert(JSON.stringify(await qRows("phase(E, C, D)")) === JSON.stringify([
    ["CL_A", "P_NEW", ""],
    ["CL_B", "P_NEW", ""],
    ["D1", "P_EXIST", ""],
    ["W1", "P_EXIST", ""],
    ["W2", "P_EXIST", "P_NEW"],
  ]), `phase rows mismatch: ${JSON.stringify(await qRows("phase(E, C, D)"))}`);
  assert(JSON.stringify(await qRows("linked_entity(L, E, K)")) === JSON.stringify([["LINK_S", "LINK_S/C_SUB", "Column"]]),
    `linked_entity rows mismatch: ${JSON.stringify(await qRows("linked_entity(L, E, K)"))}`);
  assert(JSON.stringify(await qRows("assembly(I, D)")) === JSON.stringify([["ASM_1", "ASM_DEF"]]),
    "assembly rows mismatch");
  assert(JSON.stringify(await qRows("panel_feeds(P, C)")) === JSON.stringify([["PNL_A", "CKT_1"]]),
    "panel_feeds rows mismatch");
  assert(JSON.stringify(await qRows("schedule_task(E, T)")) === JSON.stringify([["W1", "T1"]]),
    "schedule_task rows mismatch");

  // 4. get_entity + error shape
  const w1 = await call("get_entity", { id: "W1" });
  assert(w1.kind === "Wall" && w1.props.height === 3, `bad get_entity: ${JSON.stringify(w1)}`);
  await call("get_entity", { id: "DOES_NOT_EXIST" }, true);
  await call("query", { program: "p(X) :- q(X.", query: "p(X)" }, true);

  // 5. propose_transaction: strict core schema rejection + diagnostic delta + 6 trades
  for (const badOps of [
    [{ op: "create", id: "X1", kind: "NoSuchKind", props: {} }],
    [{ op: "set", id: "W1", key: "_name", value: "HACK" }],
    [{ op: "set", id: "W1", key: "height", value: "tall" }],
    [{ op: "set", id: "W1", key: "nonexistent_prop", value: 1 }],
    [{ op: "create", id: "GD1", kind: "GeometryDiagnostic", props: {} }],
  ]) {
    const r = await call("propose_transaction", { ops: badOps });
    assert(r.valid === false && Array.isArray(r.reasons) && r.reasons.length > 0,
      `expected valid:false for ${JSON.stringify(badOps)}, got ${JSON.stringify(r)}`);
  }
  const propDiag = await call("propose_transaction", {
    ops: [{ op: "create", id: "W_BAD2", kind: "Wall", props: { level: { ref: "MISSING_L" }, type: { ref: "WT1" }, x1: 0, y1: 12, x2: 2, y2: 12, height: 3 } }],
  });
  assert(propDiag.valid === true, `expected valid:true, got ${JSON.stringify(propDiag)}`);
  assert(propDiag.diagnostics.after === propDiag.diagnostics.before + 1,
    `expected +1 diagnostic delta: ${JSON.stringify(propDiag.diagnostics)}`);
  assert(propDiag.diagnostics.new.some((d) => d.entity === "W_BAD2" && d.code === "geom.dangling_ref"),
    `missing W_BAD2 in diagnostics.new: ${JSON.stringify(propDiag.diagnostics)}`);
  const tradeKeys = Object.keys(propDiag.trades).sort();
  assert(JSON.stringify(tradeKeys) === JSON.stringify(["arch", "carbon", "cost_schedule", "energy", "mep", "struct"]),
    `expected 6 trades in propose_transaction, got ${tradeKeys}`);
  // Unchanged hash after propose
  assert((await client.readResource({ uri: "bim://doc/hash" }, T)).contents[0].text === hash0, "propose mutated doc");

  // commit_transaction valid + stale/unknown rejection
  const propCommit = await call("propose_transaction", { ops: [{ op: "set", id: "W1", key: "height", value: 3.1 }] });
  const committed = await call("commit_transaction", { tx: propCommit.tx });
  assert(/^[0-9a-f]{16}$/.test(committed.hash) && committed.hash !== hash0, "commit failed");
  await call("commit_transaction", { tx: propCommit.tx }, true);
  await call("commit_transaction", { tx: "tx-missing" }, true);

  // 6. solve_trade across all 6 built-in engines
  for (const trade of ["arch", "struct", "mep", "energy", "carbon", "cost_schedule"]) {
    const out = await call("solve_trade", { trade });
    assert(out && typeof out === "object", `solve_trade(${trade}) empty`);
  }
  await call("solve_trade", { trade: "unknown_trade" }, true);

  // 7. structural_utilization includes slabs and punching_shear sorted descending
  const su = await call("structural_utilization", {});
  for (const k of ["members", "slabs", "punching_shear", "lintels", "walls", "foundations"]) {
    assert(Array.isArray(su[k]), `structural_utilization missing array ${k}`);
    for (let i = 1; i < su[k].length; i++) {
      assert(su[k][i - 1].utilization >= su[k][i].utilization, `${k} not sorted descending`);
    }
  }
  assert(su.slabs.length >= 1, `expected >= 1 slab utilization row: ${JSON.stringify(su)}`);
  assert(su.punching_shear.length >= 1, `expected >= 1 punching_shear row: ${JSON.stringify(su)}`);

  // 8. validate + geometry_diagnostics
  const val = await call("validate", { standard: "ibc" });
  assert(val.violations.some((v) => v.rule === "IBC-1010.1.1" && v.entity === "D1"),
    `validate missing IBC violation on D1: ${JSON.stringify(val)}`);
  assert(val.geometry_diagnostics.some((d) => d.entity === "W_BAD"), "validate missing geometry_diagnostics");
  await call("validate", { standard: "no-such-pack" }, true);
  const gd = await call("geometry_diagnostics", {});
  assert(gd.diagnostics.some((d) => d.entity === "W_BAD"), "geometry_diagnostics missing W_BAD");

  // 9. clash_matrix with phase/option/discipline/clearance
  const clashExist = await call("clash_matrix", { phase: "P_EXIST" });
  assert(!clashExist.hard.some((c) => c.a === "CL_A" && c.b === "CL_B"),
    `expected CL_A/CL_B excluded in P_EXIST, got ${JSON.stringify(clashExist)}`);
  const clashNew = await call("clash_matrix", { phase: "P_NEW", discipline: "struct" });
  assert(clashNew.hard.some((c) => c.a === "CL_A" && c.b === "CL_B"),
    `expected CL_A/CL_B clash in P_NEW: ${JSON.stringify(clashNew)}`);
  await call("clash_matrix", { clearance: -1 }, true);

  // 10. render_view: detail:, phase, option, datetime (and sun+datetime error)
  const detSvg = await call("render_view", { view: "detail:plan:L0@1.2@0,-0.5,4,1;scale=20", format: "svg" });
  assert(detSvg.svg.includes('id="detail-crop"'), "detail SVG missing detail-crop");
  const svgExist = await call("render_view", { view: "plan:L0@1.2", format: "svg", phase: "P_EXIST" });
  const svgNew = await call("render_view", { view: "plan:L0@1.2", format: "svg", phase: "P_NEW" });
  assert(svgExist.svg !== svgNew.svg, "phase filter did not change SVG");
  const svgOptA = await call("render_view", { view: "plan:L0@1.2", format: "svg", option: "OPT_A" });
  const svgOptB = await call("render_view", { view: "plan:L0@1.2", format: "svg", option: "OPT_B" });
  assert(svgOptA.svg !== svgOptB.svg, "option filter did not change SVG");
  await call("render_view", { view: "iso", format: "png", sun: "35,45", datetime: "2026-06-21T12:00:00Z" }, true);
  // Attempt PNG render with datetime (skip only if headless environment lacks any GPU adapter)
  const pngRes = await client.callTool({
    name: "render_view",
    arguments: { view: "iso", format: "png", size: "128x96", datetime: "2026-06-21T12:00:00Z", phase: "P_NEW" },
  }, undefined, T);
  if (pngRes.isError) {
    const msg = textOf(pngRes).join(" ");
    assert(/adapter|gpu|vulkan|wgpu|surface/i.test(msg), `unexpected PNG render error: ${msg}`);
    console.error(`WARN: headless PNG render skipped: ${msg}`);
  } else {
    const pngBytes = Buffer.from(pngRes.structuredContent.png_base64, "base64");
    assert(pngBytes.subarray(0, 4).toString("hex") === "89504e47", "invalid PNG magic");
    assert(pngRes.structuredContent.width === 128 && pngRes.structuredContent.height === 96, "bad PNG size");
  }

  // 11. compose_sheet 1-to-N
  const singleSheet = {
    size: "A3",
    viewports: [{ view: "plan:L0@1.2", scale: 100, x: 15, y: 120, w: 180, h: 140 }],
    title: { project: "T28.2", number: "A-01" },
  };
  const sSvg = await call("compose_sheet", { spec: singleSheet, format: "svg" });
  assert(sSvg.svg.includes("A-01"), "single sheet SVG missing title");
  const multiSpec = {
    sheets: [
      singleSheet,
      {
        size: "A3",
        viewports: [{ view: "elevation:s", scale: "auto", x: 15, y: 120, w: 180, h: 140 }],
        title: { project: "T28.2", number: "A-02", scale: "AUTO" },
      },
    ],
  };
  const mSvg = await call("compose_sheet", { spec: multiSpec, format: "svg" });
  assert(mSvg.svg.includes('data-sheet-count="2"') && mSvg.svg.includes("A-02"), "multi-sheet SVG failed");
  const mDxf = await call("compose_sheet", { spec: multiSpec, format: "dxf" });
  assert(mDxf.dxf.includes("*Paper_Space0") && mDxf.dxf.includes("A-02"), "multi-sheet DXF failed");
  const mPdf = await call("compose_sheet", { spec: multiSpec, format: "pdf" });
  const pdfTxt = Buffer.from(mPdf.pdf_base64, "base64").toString("latin1");
  assert(pdfTxt.startsWith("%PDF-1.7\n") && pdfTxt.includes("/Count 2"), "multi-sheet PDF failed");

  // 12. route_mep with "all"
  const routedAll = await call("route_mep", { system: "all", dry_run: true });
  assert(routedAll.all === true && routedAll.dry_run === true, `route_mep all mismatch: ${JSON.stringify(routedAll)}`);
  await call("route_mep", { system: "NO_SYS", dry_run: true }, true);

  // 13. catalog_list + catalog_use
  const cats = await call("catalog_list", {});
  assert(cats.catalogs.some((c) => c.catalog === "demo" && c.products.some((p) => p.sku === "CHAIR1")),
    `catalog_list mismatch: ${JSON.stringify(cats)}`);
  const used = await call("catalog_use", { ref: "demo:CHAIR1" });
  assert(used.id === "demo:CHAIR1" && used.material === "demo:CHAIR1:mat", `catalog_use mismatch: ${JSON.stringify(used)}`);
  await call("catalog_use", { ref: "demo:MISSING" }, true);

  // 14. sketch
  const sk = await call("sketch", {
    commands: [
      { op: "rect", shape: "SK1", corner: [15, 0, 0], u: [2, 0, 0], v: [0, 2, 0] },
    ],
  });
  assert(/^[0-9a-f]{16}$/.test(sk.hash) && sk.shapes.includes("SK1"), `sketch mismatch: ${JSON.stringify(sk)}`);
  await call("sketch", { commands: [{ op: "bogus", shape: "SK1" }] }, true);

  // 15. export_model incl. gbxml
  const ifc = await call("export_model", { format: "ifc" });
  assert(ifc.ifc.includes("IFC4X3_ADD2"), "IFC export missing IFC4X3_ADD2");
  const ifcj = await call("export_model", { format: "ifcjson" });
  assert(ifcj.ifcjson.includes('"ifcJSON"'), "ifcjson export invalid");
  const gltf = await call("export_model", { format: "gltf" });
  assert(JSON.parse(gltf.gltf).asset?.version === "2.0", "gltf export invalid");
  const glb = await call("export_model", { format: "glb" });
  assert(Buffer.from(glb.data_base64, "base64").subarray(0, 4).toString("ascii") === "glTF", "glb magic invalid");
  const gbxml = await call("export_model", { format: "gbxml" });
  assert(gbxml.gbxml.includes("<gbXML"), "gbxml export invalid");
  await call("export_model", { format: "obj" }, true);

  // 16. bcf_issue: create -> list -> update
  const created = await call("bcf_issue", { action: "create", title: "Check beam", entities: ["W1"] });
  assert(created.status === "Open" && created.title === "Check beam", `bcf create failed: ${JSON.stringify(created)}`);
  const listed = await call("bcf_issue", { action: "list" });
  assert(listed.issues.some((i) => i.id === created.id), "bcf list missing created issue");
  const updated = await call("bcf_issue", { action: "update", id: created.id, status: "Closed" });
  assert(updated.status === "Closed", "bcf update failed");
  await call("bcf_issue", { action: "update", id: "MISSING" }, true);

  // 17. spatial_query: within, nearest, raycast, clearance
  const wHits = await call("spatial_query", { kind: "within", min: [2.5, 2.5, 0], max: [3.5, 3.5, 5] });
  assert(wHits.hits.some((h) => h.entity === "CH1"), `within missing CH1: ${JSON.stringify(wHits)}`);
  const nHits = await call("spatial_query", { kind: "nearest", point: [3, 3, 2], k: 2 });
  assert(nHits.hits.length === 2 && nHits.hits[0].entity === "CH1", `nearest mismatch: ${JSON.stringify(nHits)}`);
  const rHits = await call("spatial_query", { kind: "raycast", origin: [3, -2, 2], direction: [0, 1, 0] });
  assert(rHits.hits.length >= 1 && rHits.hits[0].point.length === 3, `raycast mismatch: ${JSON.stringify(rHits)}`);
  const cHits = await call("spatial_query", { kind: "clearance", entity: "C1", radius: 1.0 });
  assert(cHits.hits.length >= 1, `clearance mismatch: ${JSON.stringify(cHits)}`);
  await call("spatial_query", { kind: "bogus" }, true);

  console.log("All 18 MCP tools, resources, error shapes, and 7 Datalog relations verified.");
} finally {
  await transport.close().catch(() => {});
}
