"""External-oracle checker for T12.1: full IFC4 arch/struct/site export with 3D geometry.

Usage:
  check.py fixture <tmp_dir>
  check.py check <model.ifc> <model2.ifc>
"""
import json
import math
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib"))
import v2


def build_fixture(tmp_dir):
    ops = [
        # Site with TrueNorth and simple terrain mesh
        v2.create("site", "Site", {
            "name": "T12.1 Test Site",
            "ground_elevation": 0.0,
            "true_north_angle": 0.35,
            "display_units": "mm",
            "terrain_vertices": [
                -5.0, -5.0, -0.2,
                15.0, -5.0, -0.1,
                15.0, 12.0, 0.1,
                -5.0, 12.0, 0.0,
            ],
            "terrain_triangles": [0, 1, 2, 0, 2, 3],
        }),
        # Levels
        v2.create("lvl0", "Level", {"elevation": 0.0}),
        v2.create("lvl1", "Level", {"elevation": 3.0}),
        # Grids
        v2.create("grid-a", "Grid", {"label": "A", "x1": 0.0, "y1": -1.0, "x2": 0.0, "y2": 7.0}),
        v2.create("grid-1", "Grid", {"label": "1", "x1": -1.0, "y1": 0.0, "x2": 9.0, "y2": 0.0}),
        # Materials
        v2.create("mat-brick", "Material", {
            "name": "Brick",
            "density": 1800.0,
            "conductivity": 0.77,
            "base_color": "#b45a3c",
            "roughness": 0.85,
            "hatch_pattern": "brick",
        }),
        v2.create("mat-insul", "Material", {
            "name": "Mineral Wool",
            "density": 40.0,
            "conductivity": 0.035,
            "base_color": "#e8d890",
            "roughness": 0.95,
            "hatch_pattern": "insulation",
        }),
        v2.create("mat-block", "Material", {
            "name": "Concrete Block",
            "density": 1400.0,
            "conductivity": 0.51,
            "base_color": "#a0a4a8",
            "roughness": 0.85,
            "hatch_pattern": "concrete",
        }),
        v2.create("mat-conc", "Material", {
            "name": "Structural Concrete",
            "density": 2400.0,
            "conductivity": 1.4,
            "E": 30e9,
            "base_color": "#b0b4b8",
            "roughness": 0.8,
            "hatch_pattern": "concrete",
        }),
        v2.create("mat-timber", "Material", {
            "name": "Softwood Timber",
            "density": 500.0,
            "conductivity": 0.13,
            "E": 11e9,
            "base_color": "#9c6f44",
            "roughness": 0.65,
            "hatch_pattern": "wood",
        }),
        v2.create("mat-glass", "Material", {
            "name": "Clear Glazing",
            "density": 2500.0,
            "conductivity": 1.0,
            "base_color": "#cde6f5",
            "roughness": 0.08,
            "transmission": 0.78,
            "hatch_pattern": "glass",
        }),
        v2.create("mat-steel", "Material", {
            "name": "Steel",
            "density": 7850.0,
            "conductivity": 50.0,
            "E": 210e9,
            "fy": 355e6,
            "base_color": "#7b848c",
            "roughness": 0.3,
            "metallic": 0.9,
            "hatch_pattern": "steel",
        }),
        # Multi-layer WallType (no nested layers list)
        v2.create("wt-ext", "WallType", {
            "layer_thickness": [0.10, 0.10, 0.10],
            "layer_material": [v2.ref("mat-brick"), v2.ref("mat-insul"), v2.ref("mat-block")],
        }),
        # Perimeter walls
        v2.create("w-s", "Wall", {"level": v2.ref("lvl0"), "x1": 0.0, "y1": 0.0, "x2": 8.0, "y2": 0.0, "height": 3.0, "type": v2.ref("wt-ext")}),
        v2.create("w-e", "Wall", {"level": v2.ref("lvl0"), "x1": 8.0, "y1": 0.0, "x2": 8.0, "y2": 6.0, "height": 3.0, "type": v2.ref("wt-ext")}),
        v2.create("w-n", "Wall", {"level": v2.ref("lvl0"), "x1": 8.0, "y1": 6.0, "x2": 0.0, "y2": 6.0, "height": 3.0, "type": v2.ref("wt-ext")}),
        v2.create("w-w", "Wall", {"level": v2.ref("lvl0"), "x1": 0.0, "y1": 6.0, "x2": 0.0, "y2": 0.0, "height": 3.0, "type": v2.ref("wt-ext")}),
        # 3D door and window openings
        v2.create("door-1", "Opening", {
            "host": v2.ref("w-s"),
            "kind": "door",
            "offset": 1.2,
            "sill": 0.0,
            "width": 0.9,
            "height": 2.1,
            "swing": "left_in",
            "frame_material": v2.ref("mat-timber"),
            "leaf_material": v2.ref("mat-timber"),
        }),
        v2.create("win-1", "Opening", {
            "host": v2.ref("w-s"),
            "kind": "window",
            "offset": 4.2,
            "sill": 0.9,
            "width": 1.8,
            "height": 1.2,
            "mullions_x": 1,
            "mullions_y": 0,
            "frame_material": v2.ref("mat-timber"),
            "glass_material": v2.ref("mat-glass"),
        }),
        # Slab + covering product
        v2.create("prod-tile", "Product", {
            "catalog": "core",
            "catalog_version": "1.0.0",
            "sku": "TILE-01",
            "category": "finish",
            "name": "Porcelain Tile",
            "manufacturer": "OpenBIM",
            "material": v2.ref("mat-conc"),
        }),
        v2.create("slab-0", "Slab", {
            "level": v2.ref("lvl0"),
            "boundary": [0.0, 0.0, 8.0, 0.0, 8.0, 6.0, 0.0, 6.0],
            "thickness": 0.2,
            "material": v2.ref("mat-conc"),
            "finish_top": v2.ref("prod-tile"),
        }),
        # Column + Beam + Strip/Pad Foundations
        v2.create("col-1", "Column", {
            "x": 4.0,
            "y": 3.0,
            "base": v2.ref("lvl0"),
            "top": v2.ref("lvl1"),
            "section_b": 0.25,
            "section_h": 0.25,
            "material": v2.ref("mat-conc"),
        }),
        v2.create("beam-1", "Beam", {
            "level": v2.ref("lvl1"),
            "x1": 0.0,
            "y1": 3.0,
            "x2": 8.0,
            "y2": 3.0,
            "section_b": 0.20,
            "section_h": 0.35,
            "material": v2.ref("mat-steel"),
        }),
        v2.create("fdn-strip", "Foundation", {
            "kind": "strip",
            "host": v2.ref("w-s"),
            "width": 0.6,
            "depth": 0.5,
            "thickness": 0.25,
            "material": v2.ref("mat-conc"),
        }),
        v2.create("fdn-pad", "Foundation", {
            "kind": "pad",
            "host": v2.ref("col-1"),
            "width": 1.0,
            "depth": 0.5,
            "thickness": 0.35,
            "material": v2.ref("mat-conc"),
        }),
        # CurtainWall
        v2.create("cw-1", "CurtainWall", {
            "level": v2.ref("lvl0"),
            "x1": 8.0,
            "y1": 0.5,
            "x2": 8.0,
            "y2": 5.5,
            "height": 2.8,
            "u_spacing": 1.25,
            "v_spacing": 1.4,
            "mullion_width": 0.06,
            "mullion_depth": 0.12,
            "panel_thickness": 0.024,
            "mullion_material": v2.ref("mat-steel"),
            "glass_material": v2.ref("mat-glass"),
        }),
        # Roof + RoofPlane
        v2.create("roof-1", "Roof", {
            "level": v2.ref("lvl1"),
            "material": v2.ref("mat-brick"),
            "fascia_depth": 0.2,
            "soffit_width": 0.25,
            "gutter": True,
        }),
        v2.create("rp-1", "RoofPlane", {
            "roof": v2.ref("roof-1"),
            "boundary": [-0.3, -0.3, 8.3, -0.3, 8.3, 3.0, -0.3, 3.0],
            "slope": 0.5,
            "angle": math.pi / 2.0,
            "thickness": 0.22,
            "base": 0.0,
        }),
        v2.create("rp-2", "RoofPlane", {
            "roof": v2.ref("roof-1"),
            "boundary": [-0.3, 3.0, 8.3, 3.0, 8.3, 6.3, -0.3, 6.3],
            "slope": 0.5,
            "angle": -math.pi / 2.0,
            "thickness": 0.22,
            "base": 1.65,
        }),
        # Stair + StairFlight + StairLanding + Railing
        v2.create("stair-1", "Stair", {
            "base": v2.ref("lvl0"),
            "top": v2.ref("lvl1"),
            "structure": "waist_slab",
            "waist_thickness": 0.18,
            "material": v2.ref("mat-conc"),
        }),
        v2.create("flight-1", "StairFlight", {
            "stair": v2.ref("stair-1"),
            "x": 1.5,
            "y": 1.0,
            "z": 0.0,
            "angle": 0.0,
            "width": 1.0,
            "riser_count": 8,
            "tread": 0.28,
        }),
        v2.create("landing-1", "StairLanding", {
            "stair": v2.ref("stair-1"),
            "boundary": [3.74, 0.5, 4.94, 0.5, 4.94, 1.5, 3.74, 1.5],
            "elevation": 1.5,
            "thickness": 0.18,
        }),
        v2.create("rail-1", "Railing", {
            "level": v2.ref("lvl0"),
            "stair": v2.ref("stair-1"),
            "side": "right",
            "height": 1.0,
            "post_spacing": 1.0,
            "rail_radius": 0.025,
            "material": v2.ref("mat-steel"),
        }),
        # Ramp
        v2.create("ramp-1", "Ramp", {
            "base": v2.ref("lvl0"),
            "top": v2.ref("lvl1"),
            "x": 2.0,
            "y": -2.0,
            "angle": 0.0,
            "width": 1.2,
            "length": 6.0,
            "material": v2.ref("mat-conc"),
        }),
        # Space (NO boundary)
        v2.create("space-1", "Space", {
            "level": v2.ref("lvl0"),
            "x": 4.0,
            "y": 3.0,
            "name": "Living Room",
            "use": "living",
        }),
        # Furniture
        v2.create("prod-chair", "Product", {
            "catalog": "core",
            "catalog_version": "1.0.0",
            "sku": "CHAIR-01",
            "category": "furniture",
            "name": "Dining Chair",
            "manufacturer": "OpenBIM",
            "material": v2.ref("mat-timber"),
        }),
        v2.create("furn-1", "Furniture", {
            "level": v2.ref("lvl0"),
            "x": 6.0,
            "y": 4.5,
            "angle": 0.0,
            "product": v2.ref("prod-chair"),
            "size": [0.5, 0.5, 0.85],
        }),
    ]
    out_path = os.path.join(tmp_dir, "ops.json")
    with open(out_path, "w") as f:
        json.dump(v2.ops_doc(*ops), f, indent=2)


def has_3d_representation(ent):
    rep = getattr(ent, "Representation", None)
    if rep is None:
        return False
    for r in getattr(rep, "Representations", None) or []:
        items = getattr(r, "Items", None) or []
        if len(items) > 0:
            return True
    return False


def mesh_volume(geom_settings, ent):
    import ifcopenshell.geom

    try:
        shape = ifcopenshell.geom.create_shape(geom_settings, ent)
    except Exception:
        return 0.0
    verts = shape.geometry.verts
    faces = shape.geometry.faces
    if not verts or not faces:
        return 0.0
    vol = 0.0
    for i in range(0, len(faces), 3):
        i0, i1, i2 = faces[i] * 3, faces[i + 1] * 3, faces[i + 2] * 3
        x0, y0, z0 = verts[i0], verts[i0 + 1], verts[i0 + 2]
        x1, y1, z1 = verts[i1], verts[i1 + 1], verts[i1 + 2]
        x2, y2, z2 = verts[i2], verts[i2 + 1], verts[i2 + 2]
        vol += (x0 * (y1 * z2 - z1 * y2) - y0 * (x1 * z2 - z1 * x2) + z0 * (x1 * y2 - y1 * x2)) / 6.0
    return abs(vol)


def check_ifc(ifc_path, ifc2_path):
    import ifcopenshell
    import ifcopenshell.geom
    import ifcopenshell.util.element
    import ifcopenshell.validate

    model = ifcopenshell.open(ifc_path)
    model2 = ifcopenshell.open(ifc2_path)

    # 1. Schema validation
    if model.schema != "IFC4":
        v2.fail(f"expected IFC4 schema, got {model.schema!r}")
    logger = ifcopenshell.validate.json_logger()
    ifcopenshell.validate.validate(model, logger)
    errors = [s for s in logger.statements if s.get("level") == "error"]
    if errors:
        v2.fail(f"ifcopenshell schema validation reported {len(errors)} error(s): {errors[:3]}")

    # 2. GlobalId determinism across two exports
    gids1 = sorted(e.GlobalId for e in model.by_type("IfcRoot") if getattr(e, "GlobalId", None))
    gids2 = sorted(e.GlobalId for e in model2.by_type("IfcRoot") if getattr(e, "GlobalId", None))
    if gids1 != gids2:
        v2.fail("GlobalIds changed between two identical IFC4 exports")

    # 3. Required IFC4 classes present
    required_classes = [
        "IfcSite",
        "IfcGrid",
        "IfcWall",
        "IfcDoor",
        "IfcWindow",
        "IfcSlab",
        "IfcColumn",
        "IfcBeam",
        "IfcFooting",
        "IfcCurtainWall",
        "IfcRoof",
        "IfcStair",
        "IfcStairFlight",
        "IfcRailing",
        "IfcRamp",
        "IfcSpace",
        "IfcCovering",
        "IfcFurnishingElement",
    ]
    for cls in required_classes:
        ents = model.by_type(cls)
        if not ents:
            v2.fail(f"missing required IFC4 entity class: {cls}")

    # 3b. Stair landings are exported as IFC4-valid IfcSlab with PredefinedType == 'LANDING'
    landings = [s for s in model.by_type("IfcSlab") if getattr(s, "PredefinedType", None) == "LANDING"]
    if not landings:
        v2.fail("missing required stair landing (IfcSlab with PredefinedType == 'LANDING')")

    # 4. IfcSite TrueNorth check
    ctxs = model.by_type("IfcGeometricRepresentationContext")
    has_true_north = False
    for c in ctxs:
        tn = getattr(c, "TrueNorth", None)
        if tn is not None and getattr(tn, "DirectionRatios", None):
            has_true_north = True
            break
    if not has_true_north:
        v2.fail("IfcGeometricRepresentationContext.TrueNorth not populated from Site.true_north_angle")

    # 5. IfcSpace Qto_SpaceBaseQuantities check
    spaces = model.by_type("IfcSpace")
    space_qto_ok = False
    for sp in spaces:
        qtos = ifcopenshell.util.element.get_psets(sp, qtos_only=True)
        if "Qto_SpaceBaseQuantities" in qtos:
            space_qto_ok = True
            break
    if not space_qto_ok:
        v2.fail("IfcSpace missing Qto_SpaceBaseQuantities")

    # 6. Non-empty 3D ShapeRepresentation & positive geometry volume on key classes
    geom_classes = [
        "IfcDoor",
        "IfcWindow",
        "IfcStairFlight",
        "IfcRailing",
        "IfcRamp",
        "IfcCurtainWall",
        "IfcFooting",
        "IfcSpace",
        "IfcCovering",
    ]
    settings = ifcopenshell.geom.settings()
    settings.set(settings.USE_WORLD_COORDS, True)
    for cls in geom_classes:
        ents = model.by_type(cls)
        if not any(has_3d_representation(e) for e in ents):
            v2.fail(f"{cls} has no non-empty ShapeRepresentation")
        if not any(mesh_volume(settings, e) > 1e-6 for e in ents):
            v2.fail(f"{cls} has no element with positive 3D geometry volume")
    if not any(has_3d_representation(e) for e in landings):
        v2.fail("IfcSlab(LANDING) has no non-empty ShapeRepresentation")
    if not any(mesh_volume(settings, e) > 1e-6 for e in landings):
        v2.fail("IfcSlab(LANDING) has no element with positive 3D geometry volume")

    # 7. Container classes must have either direct 3D rep or aggregated children with 3D reps
    for cls in ("IfcStair", "IfcRoof"):
        ents = model.by_type(cls)
        ok = False
        for e in ents:
            if has_3d_representation(e):
                ok = True
                break
            for rel in getattr(e, "IsDecomposedBy", None) or []:
                if any(has_3d_representation(ch) for ch in rel.RelatedObjects):
                    ok = True
                    break
        if not ok:
            v2.fail(f"{cls} has neither direct 3D representation nor aggregated children with 3D geometry")

    print("T12.1 IFC4 check OK")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "fixture":
        build_fixture(sys.argv[2])
    elif len(sys.argv) == 4 and sys.argv[1] == "check":
        check_ifc(sys.argv[2], sys.argv[3])
    else:
        v2.fail("usage: check.py fixture <tmp> | check <model.ifc> <model2.ifc>")
