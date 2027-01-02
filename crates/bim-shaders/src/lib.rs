//! `bim-shaders`: single-source WGSL shaders validated and transpiled to WebGL2 GLSL ES 3.00
//! (`#version 300 es`) at build time via `naga`.
//!
//! Shared across native `wgpu` (`bim-render`), WebGPU, and WebGL2 (`packages/web-viewport`).

#![forbid(unsafe_code)]

include!(concat!(env!("OUT_DIR"), "/generated_shaders.rs"));

/// Entity flag bit 0: `Site` terrain entity (enables unclipped horizon skirt clip/fade).
pub const ENTITY_FLAG_SITE: u32 = 1 << 0;
/// Entity flag bit 1: entity demolished in the active phase filter.
pub const ENTITY_FLAG_PHASE_DEMOLISHED: u32 = 1 << 1;
/// Entity flag bit 2: entity currently selected in the viewport.
pub const ENTITY_FLAG_SELECTED: u32 = 1 << 2;

/// Descriptor for one shader module's WGSL source and transpiled GLSL ES 3.00 entry points.
#[derive(Debug, Clone, Copy)]
pub struct ShaderModuleBundle {
    pub name: &'static str,
    pub wgsl: &'static str,
    pub entrypoints: &'static [(&'static str, &'static str)],
}

/// All shader modules compiled and validated from `crates/bim-shaders/wgsl/`.
pub const ALL_MODULES: &[ShaderModuleBundle] = &[
    ShaderModuleBundle {
        name: "pbr",
        wgsl: PBR_WGSL,
        entrypoints: &[
            ("vs_main", PBR_GLSL_VERT),
            ("fs_geom_mrt", PBR_GLSL_FRAG_MRT),
            ("fs_color_only", PBR_GLSL_FRAG),
            ("fs_gbuffer", PBR_GLSL_FRAG_GBUFFER),
            ("fs_glass", PBR_GLSL_FRAG_GLASS),
        ],
    },
    ShaderModuleBundle {
        name: "shadow",
        wgsl: SHADOW_WGSL,
        entrypoints: &[
            ("vs_shadow", SHADOW_GLSL_VERT),
            ("fs_shadow", SHADOW_GLSL_FRAG),
        ],
    },
    ShaderModuleBundle {
        name: "pick",
        wgsl: PICK_WGSL,
        entrypoints: &[
            ("vs_pick", PICK_GLSL_VERT),
            ("fs_pick", PICK_GLSL_FRAG),
        ],
    },
    ShaderModuleBundle {
        name: "cap",
        wgsl: CAP_WGSL,
        entrypoints: &[
            ("vs_stencil", CAP_GLSL_STENCIL_VERT),
            ("fs_stencil", CAP_GLSL_STENCIL_FRAG),
            ("vs_cap", CAP_GLSL_VERT),
            ("fs_cap", CAP_GLSL_FRAG),
            ("fs_cap_1x", CAP_GLSL_FRAG_1X),
            ("fs_cap_depth_id", CAP_GLSL_FRAG_DEPTH_ID),
        ],
    },
    ShaderModuleBundle {
        name: "sky",
        wgsl: SKY_WGSL,
        entrypoints: &[
            ("vs_full", SKY_GLSL_VERT),
            ("fs_sky", SKY_GLSL_FRAG),
        ],
    },
    ShaderModuleBundle {
        name: "outline",
        wgsl: OUTLINE_WGSL,
        entrypoints: &[
            ("vs_full", OUTLINE_GLSL_VERT),
            ("fs_outline", OUTLINE_GLSL_FRAG),
        ],
    },
    ShaderModuleBundle {
        name: "composite",
        wgsl: COMPOSITE_WGSL,
        entrypoints: &[
            ("vs_full", COMPOSITE_GLSL_VERT),
            ("fs_composite", COMPOSITE_GLSL_FRAG),
        ],
    },
];

/// Returns an ES module JavaScript string exporting all WGSL and GLSL ES 3.00 shaders for
/// direct consumption by `packages/web-viewport`.
pub fn export_js_module() -> String {
    format!(
        "// Auto-generated from crates/bim-shaders (single-source WGSL + naga GLSL ES 3.00).\nexport const BIM_SHADERS = {SHADERS_MANIFEST_JSON};\nexport default BIM_SHADERS;\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_modules_transpile_to_webgl2_glsl_es_300() {
        assert_eq!(ALL_MODULES.len(), 7);
        for module in ALL_MODULES {
            assert!(!module.wgsl.is_empty(), "{} WGSL is empty", module.name);
            assert!(!module.entrypoints.is_empty(), "{} has no entrypoints", module.name);
            for &(ep, glsl) in module.entrypoints {
                assert!(
                    glsl.starts_with("#version 300 es"),
                    "{}::{ep} missing #version 300 es header:\n{}",
                    module.name,
                    &glsl[..glsl.len().min(120)]
                );
                assert!(
                    glsl.contains("void main()"),
                    "{}::{ep} missing main() body",
                    module.name
                );
                assert!(
                    !glsl.contains("buffer "),
                    "{}::{ep} unexpectedly contains SSBO syntax incompatible with WebGL2",
                    module.name
                );
            }
        }
    }

    #[test]
    fn pbr_shader_preserves_fwidth_aa_tonemap_and_horizon_skirt_parity() {
        for (label, src) in [
            ("WGSL", PBR_WGSL),
            ("GLSL_FRAG_MRT", PBR_GLSL_FRAG_MRT),
            ("GLSL_FRAG", PBR_GLSL_FRAG),
        ] {
            assert!(
                src.contains("fwidth("),
                "{label} missing fwidth() derivative anti-aliasing"
            );
            assert!(
                src.contains("aces_filmic"),
                "{label} missing ACES Filmic tone mapping"
            );
            assert!(
                src.contains("linear_to_srgb"),
                "{label} missing linear_to_srgb transfer"
            );
            assert!(
                src.contains("clip_site_skirt_unclipped") || src.contains("discard;"),
                "{label} missing unclipped Site skirt clip"
            );
        }
        assert!(PBR_WGSL.contains("tex_id == 1u"));
        assert!(PBR_WGSL.contains("tex_id == 2u"));
        assert!(PBR_WGSL.contains("tex_id == 3u"));
        assert!(PBR_WGSL.contains("tex_id == 4u"));
        assert!(PBR_WGSL.contains("tex_id == 5u"));
        assert!(PBR_WGSL.contains("tex_id == 6u"));
        assert!(PBR_WGSL.contains("ENTITY_FLAG_SITE"));
        assert!(PBR_WGSL.contains("ENTITY_FLAG_PHASE_DEMOLISHED"));
        assert!(PBR_WGSL.contains("ENTITY_FLAG_SELECTED"));
        assert!(export_js_module().contains("export const BIM_SHADERS"));
    }

    #[test]
    fn manifest_json_contains_all_modules() {
        for module in ALL_MODULES {
            let needle = format!("\"{}\"", module.name);
            assert!(
                SHADERS_MANIFEST_JSON.contains(&needle),
                "manifest JSON missing module {}",
                module.name
            );
        }
    }
}
