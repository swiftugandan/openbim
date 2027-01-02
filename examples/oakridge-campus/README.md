# Oakridge Campus — OpenBIM v4 Federated Model

Federated campus masterplan authored purely on `"schema": 4` via `bim-sdk`, linking `examples/oakridge-house` through a confined read-only `ModelLink` (`--link-root examples`) and adding a Mobility Pavilion & Cycle Shelter demonstrating:

- **Federated `ModelLink`:** `LINK_HOUSE` mounts `oakridge-house` cleanly via confined `--link-root examples` resolution (no `..` traversal), zero `GeometryDiagnostic`s, and zero hard clashes across linked models.
- **Site & Earthworks:** `SITE_CAMPUS` (`EPSG:27700`, `earth_depth: 1.8`, `display_units: "mm"`) with `GP_PAVILION` `GradingPad` (`batter_slope: 2.5`).
- **Parametric Pavilion:** Curved arc masonry wall (`W_PAV_ARC_E`, `arc_bulge: 0.65`), curved landscape wall (`W_LANDSCAPE_ARC`, `arc_bulge: -0.60`), sloped slab (`SLAB_PAV_FLOOR`, `slope: 0.02`), zinc barrel-vault roof (`RP_PAV_VAULT`, `vault_radius: 5.2`, declarative `eave_elevation: 0.05`), live `Constraint`s (`CC_PAV_PAR`, `CC_PAV_SPAN`), and dual-bubble `Grid` (`E`–`F`, `10`–`11`).
- **Repeated Assemblies:** `ASM_SHELTER_POST` instantiated 3× as `SHELTER_POST_1..3` (`AssemblyInstance`).
- **Phasing, Options & 4D:** `Existing` / `Renovation` / `Extension` phases, competing `DesignOption`s (`OPT_PAV_VAULT` primary vs `OPT_PAV_FLAT`), and 4D `ScheduleTask` DAG (`T_SITE` → `T_PAV` / `T_ELEC` → `T_HAND`).
- **3-Phase Electrical:** `PB_CAMPUS_3P` (`400 V`, `phases: 3`, `max_amps: 125 A`) feeding `CIRC_EV_3P` EV chargers, routed via `bim route --all`.

## Regenerating

```bash
python3 examples/oakridge-campus/build.py
```

## Verification

```bash
bim diagnostics examples/oakridge-campus --link-root examples --json
bim clash examples/oakridge-campus --link-root examples --json
bim validate examples/oakridge-campus --link-root examples --standard ibc --json
```
