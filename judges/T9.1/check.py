"""T9.1 oracle: schema v2, unified Material, Site/Foundation/Grid/LineLoad, layered walls, MaterialDef
precedence, clash exclusions, T7.5 incremental budget.   Usage: python -I check.py <bim>"""
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
from v2 import *  # noqa: E402,F401,F403
import v2  # noqa: E402

CORE_KINDS = sorted("""Site Level Material WallType Wall Opening Slab SlabOpening CurtainWall Stair StairFlight StairLanding
Railing Ramp Roof RoofOpening RoofPlane Chimney Furniture Product Space Foundation Grid Point Column Beam Support
PointLoad LineLoad AreaLoad LoadCombination MepSystem Port Segment Circuit Constraint Dimension SectionMarker Issue
Shape ComponentDefinition ComponentInstance Guide Scene ConflictDiagnostic""".split())

T_TOT, WALL_L, WALL_H = 0.25, 6.0, 3.0
LAYERS = [("MBrick", 0.10), ("MIns", 0.05), ("MGyp", 0.10)]


def hue(rgba):
    r, g, b = rgba[:3]
    return "r" if r > max(g, b) else "g" if g > max(r, b) else "b"


def main():
    b = Bim(sys.argv[1])

    # ---- schema v3 accepted, v2 rejected; _schema == 3
    d = b.project("p")
    b.apply(d, ops_doc(create("L1", "Level", {"elevation": 0.0})))
    if b.show(d, "L1")["props"].get("_schema") != 3:
        fail(f"_schema of a new entity is {b.show(d, 'L1')['props'].get('_schema')!r}, want 3")
    d1 = b.project("v2")
    h0 = b.run(["hash", d1]).stdout
    b.apply(d1, ops_doc(create("L1", "Level", {"elevation": 0.0}), schema=2), ok=(2,), name="v2.json")
    if b.run(["hash", d1]).stdout != h0:
        fail("a rejected schema-2 op file changed the document")

    # ---- 45 core kinds
    pl = b.json(["plugin", "list", d])
    if sorted(pl.get("core_kinds", [])) != CORE_KINDS:
        got = set(pl.get("core_kinds", []))
        fail(f"core_kinds != the 45 spec kinds: missing {sorted(set(CORE_KINDS) - got)}, extra {sorted(got - set(CORE_KINDS))}")

    # ---- strict Ref Material on WallType.layer_material
    d2 = b.project("bare")
    ap = b.apply(d2, ops_doc(create("L1", "Level", {"elevation": 0.0}),
                             create("WTbad", "WallType", {"layer_thickness": [0.2], "layer_material": ["brick"]}),
                             create("Wb", "Wall", {"level": ref("L1"), "x1": 0, "y1": 0, "x2": 4, "y2": 0, "height": 3, "type": ref("WTbad")})),
                 ok=(0, 2))
    rejected = ap.returncode == 2
    for cmd in (["solve", d2, "--trade", "arch", "--json"], ["validate", d2, "--json"]):
        if b.run(cmd, ok=(0, 1, 2, 3)).returncode != 0:
            rejected = True
    if not rejected:
        fail("WallType.layer_material = [\"brick\"] (bare string, not Ref Material) was accepted by apply, solve and validate")

    # ---- main fixture
    ops = [create("L1", "Level", {"elevation": 0.0}), create("L2", "Level", {"elevation": 3.0}),
           create("MBrick", "Material", {"name": "brick", "density": 1800, "conductivity": 0.7, "base_color": "#a0522d", "roughness": 0.8, "hatch_pattern": "brick"}),
           create("MIns", "Material", {"name": "insulation", "density": 30, "conductivity": 0.04, "base_color": "#e8d26a", "hatch_pattern": "insulation"}),
           create("MGyp", "Material", {"name": "gypsum", "density": 900, "conductivity": 0.25, "base_color": "#f0f0f0", "hatch_pattern": "solid"}),
           create("MGreen", "Material", {"name": "green-glass", "base_color": "#00ff00", "transmission": 0.5, "roughness": 0.2}),
           create("WT", "WallType", {"layer_thickness": [t for _, t in LAYERS], "layer_material": [ref(m) for m, _ in LAYERS]}),
           create("W1", "Wall", {"level": ref("L1"), "x1": 0, "y1": 0, "x2": WALL_L, "y2": 0, "height": WALL_H, "type": ref("WT")}),
           create("D1", "Opening", {"host": ref("W1"), "kind": "door", "offset": 1.0, "sill": 0.0, "width": 0.9, "height": 2.1}),
           # glass precedence: explicit Material > Product optical props > built-in default
           create("PB", "Product", {"catalog": "t", "catalog_version": "1", "sku": "PB", "category": "window", "name": "blue window", "manufacturer": "t",
                                    "width": 1.0, "height": 1.0, "colour": "#0000ff", "transmission": 0.4}),
           create("NA", "Opening", {"host": ref("W1"), "kind": "window", "offset": 2.5, "sill": 0.9, "width": 1.0, "height": 1.0, "product": ref("PB"), "glass_material": ref("MGreen")}),
           create("NB", "Opening", {"host": ref("W1"), "kind": "window", "offset": 3.8, "sill": 0.9, "width": 1.0, "height": 1.0, "product": ref("PB")}),
           create("NC", "Opening", {"host": ref("W1"), "kind": "window", "offset": 5.0, "sill": 0.9, "width": 0.8, "height": 1.0}),
           # Site / Foundation / Grid / LineLoad
           create("SITE", "Site", {"name": "plot", "ground_elevation": -0.1, "true_north_angle": 0.3, "display_units": "m",
                                   "terrain_vertices": [-10, -10, -0.1, 20, -10, -0.1, 5, 20, -0.1], "terrain_triangles": [0, 1, 2]}),
           create("C1", "Column", {"x": 8, "y": 8, "base": ref("L1"), "top": ref("L2"), "section_b": 0.3, "section_h": 0.3, "material": ref("MBrick")}),
           create("F1", "Foundation", {"kind": "strip", "host": ref("W1"), "width": 0.6, "depth": 0.5, "thickness": 0.3}),
           create("F2", "Foundation", {"kind": "pad", "host": ref("C1"), "width": 1.0, "depth": 0.5, "thickness": 0.4}),
           create("GA", "Grid", {"label": "A", "x1": 0, "y1": -2, "x2": 0, "y2": 10}),
           create("G1", "Grid", {"label": "1", "x1": -2, "y1": 0, "x2": 10, "y2": 0}),
           create("LL", "LineLoad", {"host": ref("W1"), "fx": 0, "fy": 0, "fz": -5000, "case": "dead"}),
           # MEP: pipes through window NC glass, through the door frame, and through solid wall
           create("SYS", "MepSystem", {"name": "cw", "service": "cold_water", "medium": "water", "density": 1000, "viscosity": 0.001})]
    pipes = {"PG": (5.4, 1.5), "PD": (1.03, 1.0), "PW": (0.5, 1.0)}  # (x, z)
    for n, (x, z) in pipes.items():
        ops += [create(n + "a", "Port", {"system": ref("SYS"), "x": x, "y": -1.0, "z": z, "kind": "source", "pressure": 3e5}),
                create(n + "b", "Port", {"system": ref("SYS"), "x": x, "y": 1.0, "z": z, "kind": "sink", "flow": 1e-4}),
                create(n, "Segment", {"from": ref(n + "a"), "to": ref(n + "b"), "shape": "round", "diameter": 0.05, "roughness": 1e-5})]
    d = b.project("main")
    b.apply(d, ops_doc(*ops))
    for eid, kind in [("SITE", "Site"), ("F1", "Foundation"), ("F2", "Foundation"), ("GA", "Grid"), ("LL", "LineLoad"), ("MBrick", "Material")]:
        s = b.show(d, eid)
        if s.get("kind") != kind:
            fail(f"bim show {eid}: kind {s.get('kind')!r}, want {kind!r}")
    if b.show(d, "SITE")["props"].get("true_north_angle") != 0.3:
        fail("Site.true_north_angle did not round-trip")
    val = b.run(["validate", d, "--json"], ok=(0, 1))
    vv = json.loads(val.stdout)
    if vv.get("dangling") or vv.get("conflicts"):
        fail(f"bim validate reports dangling/conflicts on a clean v2 model: {vv.get('dangling')} {vv.get('conflicts')}")

    # ---- layered wall: closed-form volumes, sum == wall volume, closed outer-skin mesh
    solve = b.json(["solve", d, "--trade", "arch"])
    wall = {w["id"]: w for w in solve["walls"]}["W1"]
    open_area = 0.9 * 2.1 + 1.0 + 1.0 + 0.8  # D1 + NA + NB + NC, each through the full thickness
    net_area = WALL_L * WALL_H - open_area
    close(wall["volume"], net_area * T_TOT, 1e-6, "W1 volume vs closed form")
    layers = wall.get("layers")
    if not isinstance(layers, list) or len(layers) != 3:
        fail(f"W1 layers should have 3 entries, got {layers!r}")
    for lg, (mat, t) in zip(layers, LAYERS):
        close(lg["volume"], net_area * t, 1e-6, f"layer {mat} volume vs closed form")
        if "closed" in lg and lg["closed"] is not True:
            fail(f"layer {mat} reports closed={lg['closed']!r}")
    close(sum(lg["volume"] for lg in layers), wall["volume"], 1e-12, "sum(layer volumes) vs wall volume", 1e-9)
    names = [lg.get("material") for lg in layers]
    if names != ["brick", "insulation", "gypsum"]:
        fail(f"layer materials {names!r} should be the referenced Material.name values, left-first")

    sc = b.export_gltf(d)
    wp = sc.need("W1")[0]
    assert_closed("W1", wp)
    close(volume(wp), wall["volume"], 2e-5, "glTF W1 volume vs solve volume")
    for f, vol in [("F1", 6.0 * 0.6 * 0.3)]:
        assert_closed(f, sc.need(f)[0])
        close(volume(sc.need(f)[0]), vol, 1e-4, f"{f} strip footing volume = length x width x thickness")
    assert_closed("F2", sc.need("F2")[0])
    lo, hi = sc.bbox("F2")
    if abs((lo[0] + hi[0]) / 2 - 8) > 1e-3 or abs((lo[1] + hi[1]) / 2 - 8) > 1e-3 or hi[2] > 1e-3:
        fail(f"pad F2 should be centred under column (8,8) with top at/below its base: bbox {lo} {hi}")
    if len(sc.verts("SITE")) < 3:
        fail("Site terrain produced no mesh")

    # ---- MaterialDef precedence (glass of NA explicit, NB product, NC default)
    def glass(eid):
        g = [p for p in sc.need(eid)[0] if p.mat["trans"] > 0]
        if not g:
            fail(f"{eid}: no transmissive primitive (glazing must carry KHR_materials_transmission)")
        return g[0].mat
    ga, gb, gc = glass("NA"), glass("NB"), glass("NC")
    if hue(ga["base"]) != "g" or abs(ga["trans"] - 0.5) > 1e-3:
        fail(f"NA glass should use explicit Material MGreen (green, transmission 0.5); got {ga}")
    if hue(gb["base"]) != "b" or abs(gb["trans"] - 0.4) > 1e-3:
        fail(f"NB glass should use Product optical props (blue, transmission 0.4); got {gb}")
    if abs(gc["trans"] - 0.75) > 1e-3 or abs(gc["rough"] - 0.08) > 1e-3:
        fail(f"NC glass should use the built-in glazing default (transmission 0.75, roughness 0.08); got {gc}")
    b.run(["export", d, "--format", "gltf", "--out", os.path.join(b.tmp, "again.gltf")])
    if open(os.path.join(b.tmp, "again.gltf")).read() != open(os.path.join(b.tmp, "main-m.gltf")).read():
        fail("glTF export is not deterministic (material table/order differs between runs)")

    # ---- clash: (Opening, host) excluded; foreign clashes retained
    r = b.run(["clash", d, "--json"], ok=(1,))
    cl = json.loads(r.stdout)
    pairs = {frozenset((h["a"], h["b"])) for h in cl["hard"]}
    for o in ("D1", "NA", "NB", "NC"):
        if frozenset((o, "W1")) in pairs:
            fail(f"bim clash reports the excluded pair (Opening {o}, host W1)")
    for p, other in [("PG", "NC"), ("PD", "D1"), ("PW", "W1")]:
        if frozenset((p, other)) not in pairs:
            fail(f"bim clash missed the foreign hard clash ({p}, {other}); got {sorted(map(sorted, pairs))}")

    # ---- T7.5 incremental budget on the 100k scene
    out = v2.bench_incremental(sys.argv[1])
    print(f"T9.1 check: bench incremental_ms={out['incremental_ms']}")
    print("T9.1 check: ok")


main()
