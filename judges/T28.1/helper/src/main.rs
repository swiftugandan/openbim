use std::path::Path;
use std::process::ExitCode;

use bim_doc::Document;
use bim_plugin::{sign_package, verify_package, EngineContext, WasmGenerator};
use bim_schema::KindRegistry;
use bim_sdk::{
    rect_boundary, DisplayUnits, HatchPattern, LayerRole, MepMedium, MepService, OpeningKind,
    PanelStyle, PortKind, ProjectBuilder, RoofFraming, StairStructure, Swing, Texture,
};

fn build_rust_sdk_house() -> Result<String, String> {
    let mut b = ProjectBuilder::new();
    let site = b
        .site("S1")
        .name("Oakridge SDK Test")
        .display_units(DisplayUnits::M)
        .latitude(51.5074)
        .longitude(-0.1278)
        .terrain(
            &[[-10.0, -10.0, 0.0], [20.0, -10.0, 0.0], [20.0, 20.0, 0.0], [-10.0, 20.0, 0.0]],
            &[[0, 1, 2], [0, 2, 3]],
        )
        .earth_depth(2.0)
        .id();
    b.grading_pad("GP1", &site, 0.0, &rect_boundary(-2.0, -2.0, 10.0, 8.0))
        .batter_slope(1.5);
    let l0 = b.level("L0", 0.0).name("Ground Floor").id();
    let l1 = b.level("L1", 3.0).name("First Floor").id();
    let brick = b
        .material("M_BRICK", "Facing Brick")
        .density(1800.0)
        .conductivity(0.77)
        .embodied_carbon(0.24)
        .cost_rate(130.0)
        .texture(Texture::Brick)
        .hatch_pattern(HatchPattern::Brick)
        .base_color("#a5523b")
        .id();
    let conc = b
        .material("M_CONC", "Concrete")
        .density(2400.0)
        .conductivity(1.4)
        .embodied_carbon(0.15)
        .cost_rate(110.0)
        .texture(Texture::Concrete)
        .hatch_pattern(HatchPattern::Concrete)
        .base_color("#9ca3af")
        .id();
    let timber = b
        .material("M_TIMBER", "Oak Timber")
        .density(650.0)
        .conductivity(0.13)
        .texture(Texture::Wood)
        .hatch_pattern(HatchPattern::Wood)
        .base_color("#8b5a2b")
        .id();
    let wt = b
        .wall_type("WT_EXT")
        .layer(0.102, &brick, LayerRole::Cladding)
        .layer(0.15, &conc, LayerRole::Core)
        .id();
    let ph1 = b.phase("PH1", "Construction", 1.0).id();
    let task1 = b.schedule_task("T1", "1.1", "Structure", 0.0, 30.0).id();

    let w1 = b
        .wall("W1", &l0, [0.0, 0.0], [8.0, 0.0], 3.0, &wt)
        .phase_created(&ph1)
        .wbs_task(&task1)
        .id();
    b.wall("W2", &l0, [8.0, 0.0], [8.0, 6.0], 3.0, &wt)
        .phase_created(&ph1)
        .wbs_task(&task1);
    b.wall("W3", &l0, [8.0, 6.0], [0.0, 6.0], 3.0, &wt)
        .phase_created(&ph1)
        .wbs_task(&task1);
    b.wall("W4", &l0, [0.0, 6.0], [0.0, 0.0], 3.0, &wt)
        .phase_created(&ph1)
        .wbs_task(&task1);
    b.opening("D1", &w1, OpeningKind::Door, 1.0, 0.0, 0.9, 2.1)
        .swing(Swing::LeftIn)
        .panel_style(PanelStyle::HalfGlazed)
        .tag("D1");
    b.opening("WIN1", &w1, OpeningKind::Window, 4.0, 0.9, 1.5, 1.2)
        .mullions(2, 1)
        .lintel(true)
        .sill_projection(0.06)
        .tag("W1");
    b.slab("SL0", &l0, &rect_boundary(0.0, 0.0, 8.0, 6.0), 0.2)
        .material(&conc);
    let roof = b
        .roof("R1", &l1)
        .material(&brick)
        .framing(RoofFraming::Rafters)
        .gutter(true)
        .ridge_cap(true)
        .id();
    b.roof_plane(
        "RP_S",
        &roof,
        &rect_boundary(-0.3, -0.3, 8.3, 3.0),
        0.5,
        std::f64::consts::FRAC_PI_2,
        0.2,
    )
    .eave_elevation(0.0);
    b.roof_plane(
        "RP_N",
        &roof,
        &rect_boundary(-0.3, 3.0, 8.3, 6.3),
        0.5,
        -std::f64::consts::FRAC_PI_2,
        0.2,
    )
    .eave_elevation(0.0);
    b.chimney("CH1", &l0, [7.2, 5.2], 0.6, 0.6, &brick)
        .height(5.2)
        .flue_count(1)
        .flashing(true);
    let st = b
        .stair("ST1", &l0, &l1)
        .structure(StairStructure::WaistSlab)
        .material(&timber)
        .id();
    b.stair_flight("SF1", &st, [1.5, 2.0], 0.0, 1.0, 16, 0.26);
    let sys = b
        .mep_system("ELEC", "Mains Power", MepService::Electrical, MepMedium::Electricity)
        .id();
    let pnl = b
        .panelboard("PNL1", &sys, &l0, [0.5, 5.4, 1.5], 230.0, 100.0)
        .phases(1)
        .demand_factor(0.8)
        .circuit_breaker_amps(100.0)
        .id();
    let ld = b.port("LD1", &sys, PortKind::Sink).at(4.0, 5.2, 2.4).id();
    b.circuit("C1", &pnl, 230.0, &[&ld], &[1500.0], 2.5e-6, 1.68e-8, 12.0);
    b.space("SP1", &l0, [4.0, 3.0], "Living");

    let doc = b.to_document().map_err(|e| e.to_string())?;
    assert!(doc.len() >= 20, "expected >= 20 entities, got {}", doc.len());
    b.to_ops_json().map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: helper <sign|verify|gen-ops|sdk-house> ...");
        return ExitCode::from(2);
    }
    match args[1].as_str() {
        "sign" => {
            if args.len() != 4 {
                eprintln!("usage: helper sign <pkg-dir> <seed-byte>");
                return ExitCode::from(2);
            }
            let seed_byte: u8 = match args[3].parse() {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("bad seed byte: {e}");
                    return ExitCode::from(2);
                }
            };
            let seed = [seed_byte; 32];
            match sign_package(Path::new(&args[2]), &seed) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("sign failed: {e}");
                    ExitCode::from(2)
                }
            }
        }
        "verify" => {
            if args.len() != 3 {
                eprintln!("usage: helper verify <pkg-dir>");
                return ExitCode::from(2);
            }
            match verify_package(Path::new(&args[2])) {
                Ok(true) => {
                    println!("signed");
                    ExitCode::SUCCESS
                }
                Ok(false) => {
                    println!("unsigned");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("verify failed: {e}");
                    ExitCode::from(2)
                }
            }
        }
        "gen-ops" => {
            if args.len() != 4 {
                eprintln!("usage: helper gen-ops <wasm-path> <params-json>");
                return ExitCode::from(2);
            }
            let gen = match WasmGenerator::load(Path::new(&args[2])) {
                Ok(g) => g,
                Err(e) => {
                    eprintln!("generator load failed: {e}");
                    return ExitCode::from(e.exit_code());
                }
            };
            let doc = Document::new();
            let ctx = EngineContext::new(&doc);
            let kinds = KindRegistry::core();
            match gen.generate_ops(&ctx, &kinds, &args[3]) {
                Ok((raw, _ops)) => {
                    println!("{raw}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("generator rejected: {e}");
                    ExitCode::from(e.exit_code())
                }
            }
        }
        "sdk-house" => {
            if args.len() != 3 {
                eprintln!("usage: helper sdk-house <out.json>");
                return ExitCode::from(2);
            }
            match build_rust_sdk_house() {
                Ok(json) => {
                    if let Err(e) = std::fs::write(&args[2], json) {
                        eprintln!("write failed: {e}");
                        return ExitCode::from(2);
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("sdk-house failed: {e}");
                    ExitCode::from(2)
                }
            }
        }
        other => {
            eprintln!("unknown subcommand `{other}`");
            ExitCode::from(2)
        }
    }
}
