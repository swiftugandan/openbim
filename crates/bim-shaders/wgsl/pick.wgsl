struct PickVsIn {
    @location(0) pos: vec3<f32>,
    @location(1) norm: vec3<f32>,
    @location(3) c0: vec4<f32>,
    @location(4) c1: vec4<f32>,
    @location(5) c2: vec4<f32>,
    @location(6) c3: vec4<f32>,
    @location(7) id_val: u32,
    @location(8) inst_flags: u32,
};

struct PickVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_n: vec3<f32>,
    @location(2) @interpolate(flat) id_val: u32,
    @location(3) @interpolate(flat) inst_flags: u32,
};

@vertex
fn vs_pick(in: PickVsIn) -> PickVsOut {
    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);
    let wp = model * vec4<f32>(in.pos, 1.0);
    let wn = normalize((model * vec4<f32>(in.norm, 0.0)).xyz);
    var out: PickVsOut;
    out.clip_pos = u.view_proj * wp;
    out.world_pos = wp.xyz;
    out.world_n = wn;
    out.id_val = in.id_val;
    out.inst_flags = in.inst_flags;
    return out;
}

@fragment
fn fs_pick(in: PickVsOut) -> @location(0) vec4<u32> {
    clip_section_box(in.world_pos);
    let wn_g = normalize(in.world_n);
    clip_site_skirt_unclipped(wn_g, in.inst_flags);
    let site_fade = site_horizon_fade_factor(in.world_pos, wn_g, in.inst_flags);
    if (site_fade > 0.65) {
        discard;
    }
    let id = in.id_val;
    return vec4<u32>(id & 255u, (id >> 8u) & 255u, (id >> 16u) & 255u, 255u);
}
