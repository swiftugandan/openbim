# Oakridge House — OpenBIM v2 Reference Model

Pro-grade 3-bedroom detached house (`11.0 m × 8.6 m` footprint, 2 storeys + pitched gable roof) demonstrating every OpenBIM v2 capability:

- **Site & Datums:** `Site` terrain mesh, `true_north_angle`, `display_units: "mm"`, structural `Grid` (`A`–`D`, `1`–`4`).
- **Substructure & Envelope:** Strip & pad `Foundation`s, `Material`-linked cavity external walls (`brick` + `mineral_wool` + `block` + `plaster`) and insulated internal partitions with `Wall.top_attach` clipped cleanly to the mitred gable `Roof` (`RoofPlane`s with `fascia_depth`, `soffit_width`, and `gutter`), plus a masonry chimney breast rising from foundation through ridge.
- **Openings & Circulation:** Parametric 3D doors (`swing`, `open_angle`, frame/leaf/threshold/handle) and triple-glazed windows (`mullions_x`/`mullions_y`, `sill_projection`, transmissive `glass_material`), plus a `waist_slab` `Stair` (`StairFlight` + `StairLanding` + `SlabOpening` stairwell void + `Railing`).
- **Interiors & Catalogue:** Full `catalogs/oakridge/catalog.json` with all v2 multi-part templates (`sofa`, `armchair`, `table`, `chair`, `desk`, `bed`, `wardrobe`, `kitchen_unit`, `bathtub`, `wc`, `basin`, `shower`, `radiator`, `luminaire`).
- **Structure:** Porch columns, lintels, floor/ceiling beams, supports, `LineLoad`/`AreaLoad`/`LoadCombination` passing `utilization_max`.
- **MEP:** Orthogonal cold water, hot water, drainage, supply-air HVAC, and electrical `MepSystem`s / `Circuit` routed via `bim route` with **0 hard clashes**.
- **Sheets & Validation:** `sheets/A101.json` (Ground & First Floor Plans) and `sheets/A201.json` (South/North Elevations + Longitudinal Section); 0 violations across `ibc`, `eurocode`, `uk-regs`, and `accessibility`.

## Regenerating

```bash
python3 examples/oakridge-house/build.py
```
