wit_bindgen::generate!({
    world: "generator",
    path: "../../../../crates/bim-plugin/wit-trade",
});

use serde_json::{json, Value};

struct SampleGenerator;

impl Guest for SampleGenerator {
    fn generate(_entities: Vec<Entity>, params_json: String) -> Result<String, String> {
        let params: Value = serde_json::from_str(&params_json).unwrap_or_else(|_| json!({}));
        let mode = params.get("mode").and_then(Value::as_str).unwrap_or("valid");
        let ops = match mode {
            "valid" => {
                let len = params.get("length").and_then(Value::as_f64).unwrap_or(6.0);
                json!({
                    "schema": 4,
                    "ops": [
                        {"op": "create", "id": "GL0", "kind": "Level", "props": {"elevation": 0.0, "name": "Generated Ground"}},
                        {"op": "create", "id": "GM1", "kind": "Material", "props": {"name": "Generated Brick", "density": 1800.0, "texture": "brick"}},
                        {"op": "create", "id": "GWT", "kind": "WallType", "props": {"layer_thickness": [0.2], "layer_material": [{"ref": "GM1"}], "layer_role": ["core"]}},
                        {"op": "create", "id": "GW1", "kind": "Wall", "props": {"level": {"ref": "GL0"}, "x1": 0.0, "y1": 0.0, "x2": len, "y2": 0.0, "height": 3.0, "type": {"ref": "GWT"}}}
                    ]
                })
            }
            "invalid_prop" => json!({
                "schema": 4,
                "ops": [
                    {"op": "create", "id": "BAD_L", "kind": "Level", "props": {"elevation": 0.0, "not_a_prop": 123}}
                ]
            }),
            "invalid_kind" => json!({
                "schema": 4,
                "ops": [
                    {"op": "create", "id": "BAD_K", "kind": "UnknownWidget", "props": {}}
                ]
            }),
            "invalid_schema" => json!({
                "schema": 3,
                "ops": []
            }),
            other => return Err(format!("unknown generator mode `{other}`")),
        };
        Ok(ops.to_string())
    }
}

export!(SampleGenerator);
