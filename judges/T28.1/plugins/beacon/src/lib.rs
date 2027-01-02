wit_bindgen::generate!({
    world: "geometry-provider",
    path: "../../../../crates/bim-plugin/wit-trade",
});

use serde_json::{json, Value};

struct BeaconProvider;

impl Guest for BeaconProvider {
    fn build_mesh(entity: Entity) -> Result<MeshData, String> {
        let props: Value = serde_json::from_str(&entity.props_json).unwrap_or(Value::Null);
        let cx = props.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let cy = props.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let cz = props.get("z").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let radius = props.get("radius").and_then(Value::as_f64).unwrap_or(0.5) as f32;
        let height = props.get("height").and_then(Value::as_f64).unwrap_or(3.0) as f32;
        if !(radius > 0.0 && height > 0.0) {
            return Err("beacon radius and height must be positive".into());
        }

        let sides = 8usize;
        let shaft_h = height * 0.7;
        let cap_z0 = cz + shaft_h;
        let mut positions: Vec<f32> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut material_ids: Vec<u32> = Vec::new();

        // Sub-solid 1: closed octagonal shaft (material 0).
        for i in 0..sides {
            let a = (i as f32) * std::f32::consts::TAU / (sides as f32);
            positions.extend_from_slice(&[cx + radius * a.cos(), cy + radius * a.sin(), cz]);
        }
        for i in 0..sides {
            let a = (i as f32) * std::f32::consts::TAU / (sides as f32);
            positions.extend_from_slice(&[cx + radius * a.cos(), cy + radius * a.sin(), cap_z0]);
        }
        let bot_c = (sides * 2) as u32;
        positions.extend_from_slice(&[cx, cy, cz]);
        let top_c = bot_c + 1;
        positions.extend_from_slice(&[cx, cy, cap_z0]);

        for i in 0..sides {
            let j = (i + 1) % sides;
            let b0 = i as u32;
            let b1 = j as u32;
            let t0 = (sides + i) as u32;
            let t1 = (sides + j) as u32;
            indices.extend_from_slice(&[b0, b1, t1, b0, t1, t0]);
            material_ids.extend_from_slice(&[0, 0]);
            indices.extend_from_slice(&[bot_c, b1, b0, top_c, t0, t1]);
            material_ids.extend_from_slice(&[0, 0]);
        }

        // Sub-solid 2: closed octagonal spire cap (material 1) resting on the shaft.
        let cap_base = (positions.len() / 3) as u32;
        let cap_r = radius * 1.1;
        for i in 0..sides {
            let a = (i as f32) * std::f32::consts::TAU / (sides as f32);
            positions.extend_from_slice(&[cx + cap_r * a.cos(), cy + cap_r * a.sin(), cap_z0]);
        }
        let cap_c = cap_base + (sides as u32);
        positions.extend_from_slice(&[cx, cy, cap_z0]);
        let apex = cap_c + 1;
        positions.extend_from_slice(&[cx, cy, cz + height]);

        for i in 0..sides {
            let j = (i + 1) % sides;
            let c0 = cap_base + (i as u32);
            let c1 = cap_base + (j as u32);
            indices.extend_from_slice(&[cap_c, c1, c0, c0, c1, apex]);
            material_ids.extend_from_slice(&[1, 1]);
        }

        Ok(MeshData { positions, normals: Vec::new(), indices, material_ids })
    }

    fn draw2d(entity: Entity, view_kind: String) -> Result<String, String> {
        let props: Value = serde_json::from_str(&entity.props_json).unwrap_or(Value::Null);
        let cx = props.get("x").and_then(Value::as_f64).unwrap_or(0.0);
        let cy = props.get("y").and_then(Value::as_f64).unwrap_or(0.0);
        let r = props.get("radius").and_then(Value::as_f64).unwrap_or(0.5);
        let y_ref = if view_kind == "plan" {
            cy
        } else {
            props.get("z").and_then(Value::as_f64).unwrap_or(0.0) + 1.0
        };

        let ir = json!({
            "primitives": [
                {
                    "kind": "symbol",
                    "layer": "SYMBOL",
                    "entity": entity.id,
                    "symbol_type": "beacon:Tower",
                    "origin": [cx, y_ref],
                    "rotation": 0.0,
                    "paths": [
                        {"type": "arc", "center": [cx, y_ref], "radius": r, "start_angle": 0.0, "end_angle": 3.141592653589793},
                        {"type": "arc", "center": [cx, y_ref], "radius": r, "start_angle": 3.141592653589793, "end_angle": 6.283185307179586},
                        {"type": "line", "a": [cx - r, y_ref], "b": [cx + r, y_ref]},
                        {"type": "line", "a": [cx, y_ref - r], "b": [cx, y_ref + r]}
                    ],
                    "fills": [
                        [[cx, y_ref + r * 0.4], [cx + r * 0.4, y_ref], [cx, y_ref - r * 0.4], [cx - r * 0.4, y_ref]]
                    ],
                    "texts": [
                        {"at": [cx, y_ref + r + 0.35], "text": "BCN", "height_mm": 2.5, "anchor": "center", "rotation": 0.0}
                    ]
                }
            ]
        });
        Ok(ir.to_string())
    }
}

export!(BeaconProvider);
