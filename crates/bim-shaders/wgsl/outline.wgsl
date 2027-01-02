@group(0) @binding(1)
var normal_tex: texture_2d<f32>;
@group(0) @binding(2)
var depth_tex: texture_2d<f32>;
@group(0) @binding(3)
var id_tex: texture_2d<u32>;

fn outline_view_pos(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc_x = uv.x * 2.0 - 1.0;
    let ndc_y = 1.0 - uv.y * 2.0;
    if (u.flags.x > 0.5) {
        let z_v = u.inv_proj[2][2] * depth + u.inv_proj[3][2];
        return vec3<f32>(ndc_x * u.inv_proj[0][0], ndc_y * u.inv_proj[1][1], z_v);
    }
    let inv_w = 1.0 / (u.inv_proj[2][3] * depth + u.inv_proj[3][3]);
    return vec3<f32>(
        u.inv_proj[0][0] * ndc_x * inv_w,
        u.inv_proj[1][1] * ndc_y * inv_w,
        -inv_w,
    );
}

fn outline_id_at(px: vec2<i32>, dims_i: vec2<i32>) -> u32 {
    let p = clamp(px, vec2<i32>(0), dims_i - vec2<i32>(1));
    let v = textureLoad(id_tex, p, 0);
    return v.x | (v.y << 8u) | (v.z << 16u);
}

@fragment
fn fs_outline(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let dims_u = textureDimensions(normal_tex, 0);
    let dims_i = vec2<i32>(dims_u);
    let dims_f = vec2<f32>(dims_u);
    let px = clamp(vec2<i32>(frag_coord.xy), vec2<i32>(0), dims_i - vec2<i32>(1));
    let id_c = outline_id_at(px, dims_i);
    let depth = textureLoad(depth_tex, px, 0).x;
    if (depth >= 0.99999 || id_c == 0u) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let uv = (vec2<f32>(px) + 0.5) / dims_f;
    let n_v = normalize(textureLoad(normal_tex, px, 0).xyz * 2.0 - 1.0);
    let pos_v = outline_view_pos(uv, depth);
    let lin_c = max(-pos_v.z, 0.1);
    let offsets = array<vec2<i32>, 4>(
        vec2<i32>(-1, 0),
        vec2<i32>(1, 0),
        vec2<i32>(0, -1),
        vec2<i32>(0, 1),
    );
    var max_n = 0.0;
    var max_d = 0.0;
    var id_edge = false;
    for (var k: i32 = 0; k < 4; k = k + 1) {
        let np = clamp(px + offsets[k], vec2<i32>(0), dims_i - vec2<i32>(1));
        let nd = textureLoad(depth_tex, np, 0).x;
        let nid = outline_id_at(np, dims_i);
        if (nid != id_c) {
            id_edge = true;
        }
        if (nd < 0.99999) {
            let nuv = (vec2<f32>(np) + 0.5) / dims_f;
            let nn = normalize(textureLoad(normal_tex, np, 0).xyz * 2.0 - 1.0);
            let np_v = outline_view_pos(nuv, nd);
            max_n = max(max_n, 1.0 - dot(n_v, nn));
            max_d = max(max_d, abs(lin_c - max(-np_v.z, 0.1)) / lin_c);
        } else {
            max_d = 1.0;
        }
    }
    if (u.flags.y >= 1.5) {
        let ink = id_edge || max_n > 0.16 || max_d > 0.025;
        return select(vec4<f32>(0.0), vec4<f32>(0.09, 0.11, 0.15, 1.0), ink);
    }
    let crease = clamp(smoothstep(0.22, 0.45, max_n) * 0.16 + smoothstep(0.03, 0.08, max_d) * 0.14, 0.0, 0.22);
    return vec4<f32>(0.0, 0.0, 0.0, crease);
}
