"""T9.4 oracle: catalogue templates, embedded meshes, plan symbols, catalog use/validation. Usage: python -I check.py <bim>"""
import copy
import json
import math
import os
import sys
import xml.etree.ElementTree as ET

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import *  # noqa: E402,F401,F403

CAT = "oracle"
# template -> (size [w, d, h], z_offset, min distinct materials)
FURN = {"sofa": ([2.2, 0.92, 0.85], 0, 2), "armchair": ([0.85, 0.9, 0.85], 0, 2), "table": ([1.6, 0.9, 0.75], 0, 1),
        "chair": ([0.45, 0.5, 0.9], 0, 2), "desk": ([1.4, 0.7, 0.75], 0, 2), "bed": ([1.6, 2.0, 0.5], 0, 2),
        "wardrobe": ([1.0, 0.6, 2.1], 0, 2), "kitchen_unit": ([0.6, 0.6, 0.9], 0, 2), "bathtub": ([1.7, 0.75, 0.55], 0, 2),
        "wc": ([0.4, 0.7, 0.78], 0, 2), "basin": ([0.55, 0.45, 0.85], 0, 2), "shower": ([0.9, 0.9, 2.0], 0, 2),
        "radiator": ([1.0, 0.1, 0.6], 0, 1), "luminaire": ([0.4, 0.4, 0.2], 2.4, 2)}
COLOURS = ["#4a647c", "#7a5c3a", "#c9a46b", "#8a8f98", "#d9d2c5", "#3d5a4a", "#a04040", "#607080"]
BOX_V = [[-.5, -.25, 0], [.5, -.25, 0], [.5, .25, 0], [-.5, .25, 0], [-.5, -.25, .6], [.5, -.25, .6], [.5, .25, .6], [-.5, .25, .6]]
BOX_F = [[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [2, 3, 7, 6], [3, 0, 4, 7], [1, 2, 6, 5]]


def box(x0, x1, y0, y1, z0, z1):
    v = [[x0, y0, z0], [x1, y0, z0], [x1, y1, z0], [x0, y1, z0], [x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]]
    return [c for p in v for c in p]


def write_catalog(proj, cat):
    d = os.path.join(proj, "catalogs", cat["catalog"])
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, "catalog.json"), "w") as f:
        f.write(cat["_raw"] if "_raw" in cat else json.dumps(cat))


def base_catalog():
    prods = [{"sku": "DOOR-1", "category": "door", "name": "Door", "props": {"width": 0.926, "height": 2.04, "colour": "#6b4f35", "roughness": 0.55},
              "geometry": {"template": "door", "params": {"panels": 4}}},
             {"sku": "WIN-1", "category": "window", "name": "Window", "props": {"width": 1.21, "height": 1.05, "colour": "#475569", "transmission": 0.78, "mullions_x": 1},
              "geometry": {"template": "window", "params": {"sill_projection": 0.06}}}]
    for i, (t, (size, _, _)) in enumerate(FURN.items()):
        prods.append({"sku": t.upper().replace("_", "-") + "-1", "category": "furniture", "name": t, "manufacturer": "Oracle Co",
                      "props": {"size": size, "colour": COLOURS[i % len(COLOURS)], "roughness": 0.7},
                      "geometry": {"template": t, "params": {}}})
    prods.append({"sku": "EMB-1", "category": "furniture", "name": "embedded", "props": {"size": [1.0, 0.5, 0.8], "colour": "#aa2222"},
                  "geometry": {"parts": [
                      {"role": "body", "material": {"colour": "#cc2222", "roughness": 0.5}, "vertices": [c for p in BOX_V for c in p], "faces": BOX_F},
                      {"role": "top", "material": {"colour": "#2222cc", "roughness": 0.3}, "vertices": box(-.4, .4, -.2, .2, .6, .8),
                       "faces": BOX_F}],
                      "plan_symbol": [{"kind": "rect", "x": -0.5, "y": -0.25, "width": 1.0, "height": 0.5},
                                      {"kind": "line", "x1": -0.5, "y1": 0.0, "x2": 0.5, "y2": 0.0}]}})
    return {"catalog": CAT, "version": "2027.1", "manufacturer": "Oracle", "products": prods}


def sku(t):
    return t.upper().replace("_", "-") + "-1"


def symbol_ids(svg_path):
    root = ET.parse(svg_path).getroot()
    found = set()

    def walk(el, in_sym):
        in_sym = in_sym or el.get("id") == "SYMBOL"
        e = el.get("data-entity")
        if e and in_sym:
            found.add(e)
        for c in el:
            walk(c, in_sym)
    walk(root, False)
    return found


def main():
    b = Bim(sys.argv[1])
    cat = base_catalog()
    d = b.project("p")
    write_catalog(d, cat)
    lst = b.json(["catalog", "list", d])
    prods = {p["sku"]: p for c in lst["catalogs"] for p in c["products"]}
    for t in ["door", "window"] + list(FURN):
        s = "DOOR-1" if t == "door" else "WIN-1" if t == "window" else sku(t)
        if prods.get(s, {}).get("geometry_template") != t:
            fail(f"catalog list: {s} geometry_template {prods.get(s, {}).get('geometry_template')!r}, want {t!r}")

    # ---- catalog use: Product + linked Material, idempotent, updates in place
    last = None
    for s in prods:
        r = b.run(["catalog", "use", d, f"{CAT}:{s}"])
        last = r.stdout.strip().splitlines()[-1]
        if last != f"{CAT}:{s}":
            fail(f"catalog use last stdout line {last!r}, want {CAT}:{s}")
    h1 = b.run(["hash", d]).stdout
    for s in ("SOFA-1", "DOOR-1", "EMB-1"):
        b.run(["catalog", "use", d, f"{CAT}:{s}"])
    if b.run(["hash", d]).stdout != h1:
        fail("re-running `bim catalog use` changed the document hash (not idempotent)")
    p = b.show(d, f"{CAT}:SOFA-1")
    if p["kind"] != "Product":
        fail(f"{CAT}:SOFA-1 kind {p['kind']}")
    mref = p["props"].get("material")
    if not isinstance(mref, dict) or "ref" not in mref:
        fail(f"catalog use with colour/roughness props must link a Material via Product.material, got {mref!r}")
    m = b.show(d, mref["ref"])
    if m["kind"] != "Material" or m["props"].get("roughness") != 0.7:
        fail(f"linked Material wrong: {m}")
    col_before = json.dumps(m["props"].get("base_color"))
    for pr in cat["products"]:
        if pr["sku"] == "SOFA-1":
            pr["props"]["colour"] = "#ff0000"
    write_catalog(d, cat)
    b.run(["catalog", "use", d, f"{CAT}:SOFA-1"])
    p2 = b.show(d, f"{CAT}:SOFA-1")
    if p2["props"].get("material") != mref:
        fail("re-using an updated product must update the same linked Material entity, not create a new one")
    if json.dumps(b.show(d, mref["ref"])["props"].get("base_color")) == col_before:
        fail("Material base_color was not updated by re-running `bim catalog use`")
    h2 = b.run(["hash", d]).stdout
    b.run(["catalog", "use", d, f"{CAT}:SOFA-1"])
    if b.run(["hash", d]).stdout != h2:
        fail("second catalog use of an unchanged product changed the document")
    for bad in ("nope:SOFA-1", f"{CAT}:NOPE"):
        hb = b.run(["hash", d]).stdout
        b.run(["catalog", "use", d, bad], ok=(2,))
        if b.run(["hash", d]).stdout != hb:
            fail(f"catalog use {bad} (unknown) changed the document")

    # ---- place every template
    ops = [create("L1", "Level", {"elevation": 0.0}),
           create("MW", "Material", {"name": "wall", "base_color": "#cccccc"}),
           create("WT", "WallType", {"layer_thickness": [0.2], "layer_material": [ref("MW")]}),
           create("WD", "Wall", {"level": ref("L1"), "x1": 0, "y1": 20, "x2": 10, "y2": 20, "height": 3.0, "type": ref("WT")}),
           create("OD", "Opening", {"host": ref("WD"), "kind": "door", "offset": 1.0, "sill": 0.0, "product": ref(f"{CAT}:DOOR-1")}),
           create("OW", "Opening", {"host": ref("WD"), "kind": "window", "offset": 4.0, "sill": 0.9, "product": ref(f"{CAT}:WIN-1")})]
    place = {}  # id -> (template, centre x, y, angle, size, zoff)
    for i, (t, (size, zo, _)) in enumerate(FURN.items()):
        place[f"F_{t}"] = (t, 3.0 * i, 0.0, 0.0, size, zo)
    place["F_sofa_rot"] = ("sofa", 3.0, 6.0, math.pi / 2, FURN["sofa"][0], 0)
    place["F_sofa_big"] = ("sofa", 9.0, 6.0, 0.0, [3.0, 1.0, 0.9], 0)
    place["F_emb"] = ("embedded", 15.0, 6.0, 0.0, [1.0, 0.5, 0.8], 0)
    for fid, (t, x, y, a, size, zo) in place.items():
        props = {"level": ref("L1"), "x": x, "y": y, "angle": a, "product": ref(f"{CAT}:{'EMB-1' if t == 'embedded' else sku(t)}"), "z_offset": zo}
        if fid == "F_sofa_big":
            props["size"] = size
        ops.append(create(fid, "Furniture", props))
    b.apply(d, ops_doc(*ops))
    sc = b.export_gltf(d)

    for fid, (t, x, y, a, size, zo) in place.items():
        prims = sc.need(fid)[0]
        assert_closed(fid, prims)
        lo, hi = sc.bbox(fid)
        w, dd, h = size
        if abs(math.sin(a)) > 0.5:
            w, dd = dd, w
        env_lo = [x - w / 2, y - dd / 2, zo]
        env_hi = [x + w / 2, y + dd / 2, zo + h]
        for k in range(3):
            if lo[k] < env_lo[k] - 1e-6 or hi[k] > env_hi[k] + 1e-6:
                fail(f"{fid} ({t}): bbox {list(map(float, lo))}..{list(map(float, hi))} escapes envelope {env_lo}..{env_hi}")
            if (hi[k] - lo[k]) < 0.5 * (env_hi[k] - env_lo[k]):
                fail(f"{fid} ({t}): axis {k} spans only {hi[k] - lo[k]:.3f} of {env_hi[k] - env_lo[k]:.3f} (template does not fill its envelope)")
        cols = {tuple(round(c, 3) for c in p.mat["base"]) for p in prims}
        need = FURN[t][2] if t in FURN else 2
        if len(cols) < need:
            fail(f"{fid} ({t}): needs >= {need} distinct role materials, got {len(cols)}")
    emb = {tuple(round(c, 2) for c in p.mat["base"][:3]) for p in sc.need("F_emb")[0]}
    if not any(c[0] > c[2] for c in emb) or not any(c[2] > c[0] for c in emb):
        fail(f"embedded product parts must keep their own (red / blue) materials, got {emb}")
    lo, hi = sc.bbox("F_emb")
    close(hi[2] - lo[2], 0.8, 1e-6, "embedded mesh height", 1e-6)
    # 16 templates: door + window
    for o, x0, w, h in (("OD", 1.0, 0.926, 2.04), ("OW", 4.0, 1.21, 1.05)):
        assert_closed(o, sc.need(o)[0])
        lo, hi = sc.bbox(o)
        if lo[0] < x0 - 1e-3 or hi[0] > x0 + w + 1e-3 or hi[2] > (h if o == "OD" else 0.9 + h) + 1e-3:
            fail(f"{o}: product-driven opening exceeds its {w} x {h} envelope: {lo} {hi}")
        if len({tuple(round(c, 3) for c in p.mat["base"]) for p in sc.need(o)[0]}) < 2:
            fail(f"{o}: needs distinct role materials")

    # ---- plan symbols in the SVG plan
    svg = os.path.join(b.tmp, "plan.svg")
    b.run(["export", d, "--format", "svg", "--view", "plan:L1@1.2", "--out", svg])
    got = symbol_ids(svg)
    want = [f for f, v in place.items() if v[0] != "luminaire"] + ["OD", "OW"]
    missing = [w for w in want if w not in got]
    if missing:
        fail(f"plan SVG has no SYMBOL-layer geometry with data-entity for {missing}")

    # ---- strict validation
    b.run(["catalog", "list", d, "--json"])
    cases = {}

    def mutate(name, fn):
        c = copy.deepcopy(base_catalog())
        r = fn(c)
        cases[name] = r if isinstance(r, dict) else c
    mutate("unknown template", lambda c: c["products"][2]["geometry"].update(template="teapot"))
    mutate("duplicate sku", lambda c: c["products"].append(copy.deepcopy(c["products"][0])))
    mutate("missing manufacturer", lambda c: c.pop("manufacturer"))
    mutate("missing sku", lambda c: c["products"][0].pop("sku"))
    mutate("bad vertex count", lambda c: c["products"][-1]["geometry"]["parts"][0].update(vertices=[0, 0, 0, 1, 0]))
    mutate("face index out of range", lambda c: c["products"][-1]["geometry"]["parts"][0].update(faces=[[0, 1, 99]]))
    mutate("bad plan_symbol kind", lambda c: c["products"][-1]["geometry"].update(plan_symbol=[{"kind": "blob"}]))
    mutate("furniture without size", lambda c: c["products"][2]["props"].pop("size"))
    mutate("door without width", lambda c: c["products"][0]["props"].pop("width"))
    cases["malformed json"] = {"catalog": CAT, "_raw": '{"catalog": "oracle", "products": ['}
    for name, cj in cases.items():
        pd = b.project("bad-" + name.replace(" ", "-"))
        write_catalog(pd, cj)
        r = b.run(["catalog", "list", pd, "--json"], ok=(2,), what=f"strict validation must reject '{name}': bim catalog list")
        if CAT not in r.stderr and "catalog" not in r.stderr.lower():
            fail(f"'{name}': exit 2 without naming the catalogue file on stderr: {r.stderr[:200]!r}")
    pd = b.project("bad-dir-name")
    os.makedirs(os.path.join(pd, "catalogs", "wrongdir"))
    with open(os.path.join(pd, "catalogs", "wrongdir", "catalog.json"), "w") as f:
        json.dump(base_catalog(), f)
    b.run(["catalog", "list", pd, "--json"], ok=(2,), what="strict validation must reject a directory name differing from `catalog`")
    print("T9.4 check: ok")


main()
