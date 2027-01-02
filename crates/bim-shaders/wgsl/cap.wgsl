struct StencilVsIn {
    @location(0) pos: vec3<f32>,
    @location(3) c0: vec4<f32>,
    @location(4) c1: vec4<f32>,
    @location(5) c2: vec4<f32>,
    @location(6) c3: vec4<f32>,
};

struct StencilVsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
};

@vertex
fn vs_stencil(in: StencilVsIn) -> StencilVsOut {
    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);
    let wp = model * vec4<f32>(in.pos, 1.0);
    var out: StencilVsOut;
    out.clip_pos = u.view_proj * wp;
    out.world_pos = wp.xyz;
    return out;
}

@fragment
fn fs_stencil(in: StencilVsOut) {
    let dist = dot(in.world_pos, u.clip_plane.xyz) - u.clip_plane.w;
    if (dist > 1e-5) {
        discard;
    }
}

struct CapVsOut {
    @builtin(position) clip_pos: vec4<f32>,
};

@vertex
fn vs_cap(@location(0) pos: vec3<f32>) -> CapVsOut {
    var out: CapVsOut;
    out.clip_pos = u.view_proj * vec4<f32>(pos, 1.0);
    return out;
}

struct Cap1xOut {
    @location(0) color: vec4<f32>,
    @location(1) id: vec4<u32>,
};

@fragment
fn fs_cap() -> @location(0) vec4<f32> {
    return vec4<f32>(u.cap_color.rgb, 128.0 / 255.0);
}

@fragment
fn fs_cap_1x() -> Cap1xOut {
    var out: Cap1xOut;
    out.color = vec4<f32>(u.cap_color.rgb, 128.0 / 255.0);
    out.id = vec4<u32>(0u, 0u, 0u, 0u);
    return out;
}

@fragment
fn fs_cap_depth_id() -> @location(0) vec4<u32> {
    return vec4<u32>(0u, 0u, 0u, 0u);
}
