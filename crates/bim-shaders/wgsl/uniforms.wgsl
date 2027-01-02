struct FrameUniforms {
    view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    shadow_view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,
    sun_dir: vec4<f32>,      // xyz = unit vector toward sun, w = shadow_enabled (0/1)
    box_min: vec4<f32>,      // w = box_enabled (0/1)
    box_max: vec4<f32>,
    clip_plane: vec4<f32>,
    cap_color: vec4<f32>,
    bg_color: vec4<f32>,
    mode: vec4<f32>,         // x = style (0/1/2), y = quality (0/1), z = inv_shadow_size, w = has_site_terrain (0/1)
    terrain_fade: vec4<f32>, // xy = site center XY, z = fade inner radius, w = fade outer radius
    light_info: vec4<f32>,   // x = active luminaire point light count
    point_lights: array<vec4<f32>, 8>,
};

@group(0) @binding(0)
var<uniform> u: FrameUniforms;

const PI: f32 = 3.14159265359;
const ENTITY_FLAG_SITE: u32 = 1u;
const ENTITY_FLAG_PHASE_DEMOLISHED: u32 = 2u;
const ENTITY_FLAG_SELECTED: u32 = 4u;

fn clip_section_box(wp: vec3<f32>) {
    if (u.box_min.w > 0.5) {
        let eps = 1e-5;
        if (wp.x < u.box_min.x - eps || wp.x > u.box_max.x + eps ||
            wp.y < u.box_min.y - eps || wp.y > u.box_max.y + eps ||
            wp.z < u.box_min.z - eps || wp.z > u.box_max.z + eps) {
            discard;
        }
    }
}

fn clip_site_skirt_unclipped(n_geom: vec3<f32>, inst_flags: u32) {
    if ((inst_flags & ENTITY_FLAG_SITE) != 0u && u.box_min.w < 0.5 && n_geom.z < 0.05) {
        discard;
    }
}

fn site_horizon_fade_factor(world_pos: vec3<f32>, n_geom: vec3<f32>, inst_flags: u32) -> f32 {
    if ((inst_flags & ENTITY_FLAG_SITE) == 0u || u.box_min.w >= 0.5 || u.terrain_fade.w <= u.terrain_fade.z || n_geom.z < 0.05) {
        return 0.0;
    }
    let r = length(world_pos.xy - u.terrain_fade.xy);
    return smoothstep(u.terrain_fade.z, u.terrain_fade.w, r);
}
