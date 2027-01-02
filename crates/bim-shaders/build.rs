//! Build-time WGSL validation and GLSL ES 3.00 (`#version 300 es`) transpilation via `naga`.

use std::env;
use std::fs;
use std::path::PathBuf;

use naga::back::glsl;
use naga::front::wgsl;
use naga::valid::{Capabilities, ValidationFlags, Validator};
use naga::ShaderStage;

struct ModuleSpec {
    const_prefix: &'static str,
    name: &'static str,
    parts: &'static [&'static str],
    entrypoints: &'static [(&'static str, &'static str, ShaderStage)],
}

const MODULES: &[ModuleSpec] = &[
    ModuleSpec {
        const_prefix: "PBR",
        name: "pbr",
        parts: &["sky_math.wgsl", "uniforms.wgsl", "pbr.wgsl"],
        entrypoints: &[
            ("VERT", "vs_main", ShaderStage::Vertex),
            ("FRAG_MRT", "fs_geom_mrt", ShaderStage::Fragment),
            ("FRAG", "fs_color_only", ShaderStage::Fragment),
            ("FRAG_GBUFFER", "fs_gbuffer", ShaderStage::Fragment),
            ("FRAG_GLASS", "fs_glass", ShaderStage::Fragment),
        ],
    },
    ModuleSpec {
        const_prefix: "SHADOW",
        name: "shadow",
        parts: &["sky_math.wgsl", "uniforms.wgsl", "shadow.wgsl"],
        entrypoints: &[
            ("VERT", "vs_shadow", ShaderStage::Vertex),
            ("FRAG", "fs_shadow", ShaderStage::Fragment),
        ],
    },
    ModuleSpec {
        const_prefix: "PICK",
        name: "pick",
        parts: &["sky_math.wgsl", "uniforms.wgsl", "pick.wgsl"],
        entrypoints: &[
            ("VERT", "vs_pick", ShaderStage::Vertex),
            ("FRAG", "fs_pick", ShaderStage::Fragment),
        ],
    },
    ModuleSpec {
        const_prefix: "CAP",
        name: "cap",
        parts: &["sky_math.wgsl", "uniforms.wgsl", "cap.wgsl"],
        entrypoints: &[
            ("STENCIL_VERT", "vs_stencil", ShaderStage::Vertex),
            ("STENCIL_FRAG", "fs_stencil", ShaderStage::Fragment),
            ("VERT", "vs_cap", ShaderStage::Vertex),
            ("FRAG", "fs_cap", ShaderStage::Fragment),
            ("FRAG_1X", "fs_cap_1x", ShaderStage::Fragment),
            ("FRAG_DEPTH_ID", "fs_cap_depth_id", ShaderStage::Fragment),
        ],
    },
    ModuleSpec {
        const_prefix: "SKY",
        name: "sky",
        parts: &["sky_math.wgsl", "composite_common.wgsl", "sky.wgsl"],
        entrypoints: &[
            ("VERT", "vs_full", ShaderStage::Vertex),
            ("FRAG", "fs_sky", ShaderStage::Fragment),
        ],
    },
    ModuleSpec {
        const_prefix: "OUTLINE",
        name: "outline",
        parts: &["sky_math.wgsl", "composite_common.wgsl", "outline.wgsl"],
        entrypoints: &[
            ("VERT", "vs_full", ShaderStage::Vertex),
            ("FRAG", "fs_outline", ShaderStage::Fragment),
        ],
    },
    ModuleSpec {
        const_prefix: "COMPOSITE",
        name: "composite",
        parts: &["sky_math.wgsl", "composite_common.wgsl", "composite.wgsl"],
        entrypoints: &[
            ("VERT", "vs_full", ShaderStage::Vertex),
            ("FRAG", "fs_composite", ShaderStage::Fragment),
        ],
    },
];

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn rust_raw_string(s: &str) -> String {
    // Choose a delimiter guaranteed not to appear in `s`.
    let mut hashes = String::from("####");
    while s.contains(&format!("\"{hashes}")) {
        hashes.push('#');
    }
    format!("r{hashes}\"{s}\"{hashes}")
}

fn transpile_entry(
    module: &naga::Module,
    info: &naga::valid::ModuleInfo,
    module_name: &str,
    entry_point: &str,
    stage: ShaderStage,
) -> String {
    let options = glsl::Options {
        version: glsl::Version::Embedded {
            version: 300,
            is_webgl: true,
        },
        writer_flags: glsl::WriterFlags::empty(),
        ..Default::default()
    };
    let pipeline_options = glsl::PipelineOptions {
        shader_stage: stage,
        entry_point: entry_point.to_string(),
        multiview: None,
    };
    let mut glsl_src = String::new();
    let mut writer = glsl::Writer::new(
        &mut glsl_src,
        module,
        info,
        &options,
        &pipeline_options,
        naga::proc::BoundsCheckPolicies::default(),
    )
    .unwrap_or_else(|e| {
        panic!("naga GLSL writer init failed for {module_name}::{entry_point}: {e:?}")
    });
    writer.write().unwrap_or_else(|e| {
        panic!("naga GLSL transpile failed for {module_name}::{entry_point}: {e:?}")
    });
    glsl_src
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let wgsl_dir = manifest_dir.join("wgsl");
    println!("cargo:rerun-if-changed={}", wgsl_dir.display());

    let mut validator = Validator::new(ValidationFlags::all(), Capabilities::empty());
    let mut generated_rs = String::from("// Auto-generated by build.rs via naga.\n\n");
    let mut manifest = String::from("{\n  \"version\": 4,\n  \"glslVersion\": \"300 es\",\n  \"modules\": {\n");

    for (mi, spec) in MODULES.iter().enumerate() {
        let mut combined_wgsl = String::new();
        for (pi, part) in spec.parts.iter().enumerate() {
            let path = wgsl_dir.join(part);
            println!("cargo:rerun-if-changed={}", path.display());
            let src = fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
            if pi > 0 {
                combined_wgsl.push('\n');
            }
            combined_wgsl.push_str(&format!("// --- {part} ---\n"));
            combined_wgsl.push_str(&src);
        }

        let module = wgsl::parse_str(&combined_wgsl)
            .unwrap_or_else(|e| panic!("WGSL parse failed for {}: {}", spec.name, e.emit_to_string(&combined_wgsl)));
        let info = validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("WGSL validation failed for {}: {}", spec.name, e.emit_to_string(&combined_wgsl)));

        generated_rs.push_str(&format!(
            "/// Composed WGSL source for the `{}` shader module.\npub const {}_WGSL: &str = {};\n\n",
            spec.name,
            spec.const_prefix,
            rust_raw_string(&combined_wgsl),
        ));

        if mi > 0 {
            manifest.push_str(",\n");
        }
        manifest.push_str(&format!(
            "    {}: {{\n      \"wgsl\": {},\n      \"glsl\": {{\n",
            json_escape(spec.name),
            json_escape(&combined_wgsl),
        ));

        for (ei, &(suffix, entry_point, stage)) in spec.entrypoints.iter().enumerate() {
            let glsl_src = transpile_entry(&module, &info, spec.name, entry_point, stage);
            let const_name = format!("{}_GLSL_{suffix}", spec.const_prefix);
            generated_rs.push_str(&format!(
                "/// Transpiled WebGL2 GLSL ES 3.00 source for `{}::{entry_point}`.\npub const {const_name}: &str = {};\n\n",
                spec.name,
                rust_raw_string(&glsl_src),
            ));
            if ei > 0 {
                manifest.push_str(",\n");
            }
            manifest.push_str(&format!(
                "        {}: {}",
                json_escape(entry_point),
                json_escape(&glsl_src),
            ));
        }

        manifest.push_str("\n      }\n    }");
    }

    manifest.push_str("\n  }\n}\n");

    generated_rs.push_str(&format!(
        "/// JSON manifest containing every composed WGSL module and transpiled GLSL ES 3.00 entry point.\npub const SHADERS_MANIFEST_JSON: &str = {};\n",
        rust_raw_string(&manifest),
    ));

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("generated_shaders.rs"), generated_rs)
        .expect("failed to write generated_shaders.rs");
    fs::write(out_dir.join("shaders_manifest.json"), manifest)
        .expect("failed to write shaders_manifest.json");
}
