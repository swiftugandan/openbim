# Oakridge House — OpenBIM v4 Golden Reference Model

Pro-grade 3-bedroom detached house (`11.7 m × 8.6 m` footprint, 2 storeys + pitched gable roof + integrated front porch canopy + curved barrel-vault garden studio extension) authored cleanly on `"schema": 4` using **`bim-sdk`** (zero raw op strings, zero manual `SlabOpening`/`RoofOpening` duplicates):

- **Schema & Datums:** Pure `"schema": 4` (`_schema == 4`), `Site` georeferencing (`EPSG:27700`, `survey_point`, `project_base_point`, `latitude`/`longitude`), `earth_depth: 1.5`, `GradingPad` (`GP_HOUSE`, `batter_slope: 2.0`), `true_north_angle: 0.2618 rad`, `display_units: "mm"`, and dual-bubble structural `Grid` (`A`–`D`, `1`–`4`, `bubbles: "both"`).
- **Multi-Phase & Design Options:** `Existing` / `Renovation` / `Extension` phases (`PH_EXISTING`, `PH_RENOVATION`, `PH_EXTENSION`) with competing `DesignOption`s (`OPT_GARDEN_ROOM` primary vs `OPT_CONSERVATORY` alternate).
- **Auto-Voids & Parametric Geometry:** Zero manual `SlabOpening`/`RoofOpening` entities — always-on `HostInterfaceGraph` auto-voids carve `SLAB_GROUND`, `SLAB_FIRST`, `SLAB_CEILING`, and `ROOF_MAIN` for `CHIMNEY_MAIN` and `STAIR_MAIN`. Showcases curved arc wall (`W_EXT_ARC_E`, `arc_bulge: -0.35`, lunette `top_profile`), sloped curved slab (`SLAB_GARDEN`, `slope: 0.02`), zinc warm barrel-vault roof (`RP_VAULT`, `vault_radius: 4.50`, declarative `eave_elevation: 2.65`, overhanging curved east eave), live `Constraint`s (`ALIGN_GRID`, `PARALLEL`, `PERPENDICULAR`, `DISTANCE`), and repeated patio pergola `AssemblyInstance`s (`PERG_INST_1..3`, `PERG_HDR_INST`, `PERG_RAF_INST_1..6`).
- **Structure, Energy, Carbon & 4D:** Strip/pad `Foundation`s, interior steel support column (`COL_KITCH_PIER`) driving `SLAB_FIRST` plate FEM & punching shear, `energy`/`carbon`/`cost_schedule` material properties, and 4D `ScheduleTask` DAG (`T_SUB` → `T_FRAME` → `T_ROOF`/`T_MEP` → `T_FIN`).
- **MEP (All 5 Networks):** Coordinated `bim route --all` across Cold Water, Hot Water, gravity Foul Drainage (`>= 0.0125` downhill slope to `P_DR_OUT`), MVHR Supply Air, and `PB_GROUND` (`1-phase`, `230 V`) feeding `CIRC_GROUND`.
- **Sheets & Annotations:** `SectionMarker` `A–A` (`sheet_ref: "A201"`), `DetailMarker` `D1` (`sheet_ref: "A301"`), and ISO 129-1 sheets `A101.json`, `A201.json`, `A301.json` producing a 3-page hyperlinked Unicode PDF booklet (`Café`, `m²`, `°C`, `£`, `€`, `Ω`, `±°∅`, `Résumé`).
- **Accessibility & Compliance:** Widened landing bay (`GRID_C = 7.1`, `GRID_D = 11.7`) ensures `SP_LANDING` clear turning circle `>= 1.50 m`. **0 `GeometryDiagnostic`s**, **0 hard clashes** (`--option OPT_GARDEN_ROOM`), and **0 violations** across `ibc`, `eurocode`, `uk-regs`, and `accessibility`.

## Regenerating

```bash
python3 examples/oakridge-house/build.py
```

## Golden Gate Verification

```bash
bash judges/T30.1.sh
```
