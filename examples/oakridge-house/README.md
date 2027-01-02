# Oakridge House — OpenBIM v4 Reference Model

Pro-grade 3-bedroom detached house (`11.0 m × 8.6 m` footprint, 2 storeys + pitched gable roof + integrated front porch canopy) demonstrating every OpenBIM schema v4 capability:

- **Schema & Datums:** Pure `"schema": 4` (`_schema == 4`), human-readable `Level.name`s (`Ground Floor`, `First Floor`, `Roof Eaves`, `Ridge`), solid-skirt `Site` terrain (`earth_depth: 1.5`), `true_north_angle` (`0.2618 rad`), `display_units: "mm"`, and dual-bubble structural `Grid` (`A`–`D`, `1`–`4`, `bubbles: "both"`).
- **Substructure & Envelope:** Strip & pad `Foundation`s with explicit soil `bearing_capacity`, full `3.00 m` Ground Floor exterior walls using `WallType.layer_role` (`["finish_int", "core", "insulation", "cladding"]`) and `Material` `join_priority`, `fc`, procedural PBR `texture`/`texture_scale`, and drafting `hatch_pattern`/`cut_color` so facing brick & insulation run continuously past `SLAB_FIRST` while core & interior plaster stop cleanly at the slab soffit.
- **Roof Detailing, Chimney & Attic Framing:** Mitred Welsh slate gable `Roof` (`ROOF_MAIN`) with `fascia_depth`, `soffit_width`, `bargeboard_depth`, `ridge_cap`, `gutter`, corner `downpipe`s, explicit `fascia_material`/`soffit_material`/`gutter_material`, and Fink attic `trusses` (`framing: "trusses"`, `rafter_spacing: 0.60`, `rafter_depth: 0.15`), pierced by a flush masonry `Chimney` through a `RoofOpening` (and aligned `SlabOpening`s) with stone coping, `coping_overhang`, `flue_count: 2`, and lead step-flashing collar.
- **Openings, Porch & Circulation:** Integrated pitched front porch canopy (`ROOF_PORCH` / `RP_PORCH`) supported cleanly on steel columns + header `BEAM_PORCH` (zero `#2` stub splits), explicit `D01`–`D11` / `W01`–`W17` tags, glazed `french` patio doors (`panel_style: "french"`, `glazing_ratio: 0.65`), `half_glazed` entrance door, `casement_sash: true` exterior windows with projecting stone sills (`sill_material`) and soldier-course brick lintels (`lintel: true`, `lintel_height: 0.215`, `lintel_material`), plus a `waist_slab` `Stair` with wall-enclosed `StairLanding` (`support: "wall_enclosure"`) and `Railing` with return guards.
- **Interiors & Catalogue:** Full `catalogs/oakridge/catalog.json` with multi-part templates (`sofa`, `armchair`, `table`, `chair`, `desk`, `bed`, `wardrobe`, `kitchen_unit`, `bathtub`, `wc`, `basin`, `shower`, `radiator`, `luminaire`).
- **MEP (All 5 Networks):** Cold Water, Hot Water, Foul Drainage, MVHR Supply Air, and canonical `"electrical"` (`service: "electrical"`, `medium: "electricity"`, no `density`/`viscosity`, `PB_GROUND` `Panelboard` feeding `CIRC_GROUND`) synthesized and routed orthogonally via `bim route` with positive sink pressures, `0.0` continuity residual, passing circuit voltage drop (`<= 3.0%`), and **0 hard clashes**.
- **Annotations, Sheets & Validation:** `SectionMarker` `A–A` (`sheet_ref: "A201"`), ISO 19650 `sheets/A101.json` (Ground & First Floor Plans with `auto_dims=on`, conditional North arrow, and `rooms`/`keynotes`/`openings`/`boq` tables) and `sheets/A201.json` (South/North Elevations & Longitudinal Section A–A with `auto_dims=on`, no North arrow, and `struct`/`mep` tables); **0 violations** across `ibc`, `eurocode`, `uk-regs`, and `accessibility`.

## Regenerating

```bash
python3 examples/oakridge-house/build.py
```

## Golden Gate Verification

```bash
bash judges/T20.1.sh
```
