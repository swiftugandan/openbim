struct CompositeUniforms {
    proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    cam_fwd: vec4<f32>,     // w = tan(fovy/2) for perspective, 0 for ortho
    cam_right: vec4<f32>,   // w = aspect
    cam_up: vec4<f32>,
    bg_color: vec4<f32>,
    ssao_params: vec4<f32>, // x = radius, y = bias, z = strength, w = ssao_enabled
    flags: vec4<f32>,       // x = is_ortho, y = style (0/1/2), z = quality (0/1), w = has_site_terrain
    sun_dir: vec4<f32>,     // xyz = unit vector toward sun, w = 0
};

@group(0) @binding(0)
var<uniform> u: CompositeUniforms;

@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vi & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn compute_sky_ray(uv: vec2<f32>) -> vec3<f32> {
    let ndc_x = uv.x * 2.0 - 1.0;
    let ndc_y = 1.0 - uv.y * 2.0;
    if (u.flags.x > 0.5) {
        return normalize(u.cam_fwd.xyz + u.cam_up.xyz * (ndc_y * 0.25));
    }
    let t = u.cam_fwd.w;
    let aspect = u.cam_right.w;
    return normalize(u.cam_fwd.xyz + u.cam_right.xyz * (ndc_x * aspect * t) + u.cam_up.xyz * (ndc_y * t));
}

fn sky_color_srgb(uv: vec2<f32>) -> vec3<f32> {
    let dir = compute_sky_ray(uv);
    if (u.flags.y >= 1.5) {
        return mix(vec3<f32>(0.94, 0.95, 0.97), vec3<f32>(0.88, 0.91, 0.95), clamp(dir.z * 0.5 + 0.5, 0.0, 1.0));
    }
    return sky_color_srgb_dir(dir, u.flags.w, u.sun_dir.xyz);
}
