struct ShadowVsIn {
    @location(0) pos: vec3<f32>,
    @location(1) norm: vec3<f32>,
    @location(3) c0: vec4<f32>,
    @location(4) c1: vec4<f32>,
    @location(5) c2: vec4<f32>,
    @location(6) c3: vec4<f32>,
    @location(8) inst_flags: u32,
};

struct ShadowVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_n: vec3<f32>,
    @location(2) @interpolate(flat) inst_flags: u32,
};

@vertex
fn vs_shadow(in: ShadowVsIn) -> ShadowVsOut {
    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);
    let wp = model * vec4<f32>(in.pos, 1.0);
    let wn = normalize((model * vec4<f32>(in.norm, 0.0)).xyz);
    var out: ShadowVsOut;
    out.clip_pos = u.shadow_view_proj * wp;
    out.world_pos = wp.xyz;
    out.world_n = wn;
    out.inst_flags = in.inst_flags;
    return out;
}

@fragment
fn fs_shadow(in: ShadowVsOut) {
    clip_section_box(in.world_pos);
    clip_site_skirt_unclipped(normalize(in.world_n), in.inst_flags);
}
