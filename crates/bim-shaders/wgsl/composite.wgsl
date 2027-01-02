@group(0) @binding(1)
var color_tex: texture_2d<f32>;
@group(0) @binding(2)
var normal_tex: texture_2d<f32>;
@group(0) @binding(3)
var depth_tex: texture_2d<f32>;
@group(0) @binding(4)
var id_tex: texture_2d<u32>;

fn view_pos_from_depth(uv: vec2<f32>, depth: f32) -> vec3<f32> {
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

fn id_at(px: vec2<i32>, dims_i: vec2<i32>) -> u32 {
    let p = clamp(px, vec2<i32>(0), dims_i - vec2<i32>(1));
    let v = textureLoad(id_tex, p, 0);
    return v.x | (v.y << 8u) | (v.z << 16u);
}

const SAMPLE_COUNT: u32 = 24u;
const GOLDEN_ANGLE: f32 = 2.39996323;

@fragment
fn fs_composite(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let dims_u = textureDimensions(color_tex, 0);
    let dims_i = vec2<i32>(dims_u);
    let dims_f = vec2<f32>(dims_u);
    let px = clamp(vec2<i32>(frag_coord.xy), vec2<i32>(0), dims_i - vec2<i32>(1));
    let uv = (vec2<f32>(px) + 0.5) / dims_f;
    let base = textureLoad(color_tex, px, 0);
    let depth = textureLoad(depth_tex, px, 0).x;
    let id_c = id_at(px, dims_i);
    let sky = sky_color_srgb(uv);

    if (depth >= 0.99999 && base.a < 0.01) {
        return vec4<f32>(sky, 1.0);
    }

    if (depth < 0.99999 && base.a >= 0.25 && base.a < 0.75 && id_c == 0u) {
        return vec4<f32>(base.rgb, 1.0);
    }

    if (depth >= 0.99999) {
        return vec4<f32>(mix(sky, base.rgb, base.a), 1.0);
    }
    if (id_c == 0u) {
        return vec4<f32>(base.rgb, 1.0);
    }

    var rgb = base.rgb;
    let style = u.flags.y;
    let is_presentation = u.flags.z > 0.5;
    let n_sample = textureLoad(normal_tex, px, 0);
    let n_v = normalize(n_sample.xyz * 2.0 - 1.0);
    let pos_v = view_pos_from_depth(uv, depth);

    if (u.ssao_params.w > 0.5) {
        let ref_vec = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(n_v.z) > 0.9);
        let t0 = normalize(cross(ref_vec, n_v));
        let b0 = cross(n_v, t0);

        let rot_hash = fract(sin(dot(vec2<f32>(px), vec2<f32>(12.9898, 78.233))) * 43758.5453);
        let angle = rot_hash * 6.2831853;
        let ca = cos(angle);
        let sa = sin(angle);
        let tangent = t0 * ca + b0 * sa;
        let bitangent = -t0 * sa + b0 * ca;

        let radius = u.ssao_params.x;
        let bias = u.ssao_params.y + max(-pos_v.z, 0.1) * 0.006;
        let strength = u.ssao_params.z;
        let max_dist = radius * 1.25;
        let p00 = u.proj[0][0];
        let p11 = u.proj[1][1];
        let pos_clip_x = p00 * pos_v.x;
        let pos_clip_y = p11 * pos_v.y;

        var occlusion = 0.0;
        for (var i: u32 = 0u; i < SAMPLE_COUNT; i = i + 1u) {
            let fi = f32(i);
            let z_t = 0.08 + 0.92 * ((fi + 0.5) / f32(SAMPLE_COUNT));
            let r_xy = sqrt(max(1.0 - z_t * z_t, 0.0));
            let phi = fi * GOLDEN_ANGLE;
            let dir_t = vec3<f32>(cos(phi) * r_xy, sin(phi) * r_xy, z_t);

            let r_idx = f32((i * 7u + 3u) % SAMPLE_COUNT) / f32(SAMPLE_COUNT - 1u);
            let dist_r = radius * (0.12 + 0.88 * (r_idx * r_idx));
            let sample_dir = tangent * dir_t.x + bitangent * dir_t.y + n_v * dir_t.z;
            let sample_pos = pos_v + sample_dir * dist_r;

            var s_uv = vec2<f32>(-1.0);
            if (u.flags.x > 0.5) {
                s_uv = vec2<f32>(
                    sample_pos.x * p00 * 0.5 + 0.5,
                    0.5 - sample_pos.y * p11 * 0.5,
                );
            } else {
                let s_w = -sample_pos.z;
                if (s_w <= 1e-5) {
                    continue;
                }
                let inv_sw = 1.0 / s_w;
                s_uv = vec2<f32>(
                    (pos_clip_x + p00 * sample_dir.x * dist_r) * inv_sw * 0.5 + 0.5,
                    0.5 - (pos_clip_y + p11 * sample_dir.y * dist_r) * inv_sw * 0.5,
                );
            }
            if (s_uv.x < 0.0 || s_uv.x >= 1.0 || s_uv.y < 0.0 || s_uv.y >= 1.0) {
                continue;
            }
            let s_px = clamp(vec2<i32>(s_uv * dims_f), vec2<i32>(0), dims_i - vec2<i32>(1));
            let s_depth = textureLoad(depth_tex, s_px, 0).x;
            if (s_depth >= 0.99999) {
                continue;
            }
            let occ_pos = view_pos_from_depth((vec2<f32>(s_px) + 0.5) / dims_f, s_depth);
            if (occ_pos.z >= sample_pos.z + bias) {
                let dvec = occ_pos - pos_v;
                let dist2 = dot(dvec, dvec);
                if (dist2 <= max_dist * max_dist) {
                    let weight = 1.0 - smoothstep(0.0, max_dist, sqrt(dist2));
                    occlusion = occlusion + (0.35 + 0.65 * weight);
                }
            }
        }
        let ao = clamp(1.0 - (occlusion / f32(SAMPLE_COUNT)) * strength, 0.25, 1.0);
        rgb = rgb * ao;
    }

    let do_edges = (style >= 1.5) || (is_presentation && u.ssao_params.w > 0.5);
    if (do_edges) {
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
            let nid = id_at(np, dims_i);
            if (nid != id_c) {
                id_edge = true;
            }
            if (nd < 0.99999) {
                let nuv = (vec2<f32>(np) + 0.5) / dims_f;
                let nn = normalize(textureLoad(normal_tex, np, 0).xyz * 2.0 - 1.0);
                let np_v = view_pos_from_depth(nuv, nd);
                max_n = max(max_n, 1.0 - dot(n_v, nn));
                max_d = max(max_d, abs(lin_c - max(-np_v.z, 0.1)) / lin_c);
            } else {
                max_d = 1.0;
            }
        }
        if (style >= 1.5) {
            let ink = id_edge || max_n > 0.16 || max_d > 0.025;
            if (ink) {
                rgb = vec3<f32>(0.09, 0.11, 0.15);
            }
        } else {
            let crease = smoothstep(0.22, 0.45, max_n) * 0.16 + smoothstep(0.03, 0.08, max_d) * 0.14;
            rgb = rgb * (1.0 - clamp(crease, 0.0, 0.22));
        }
    }

    return vec4<f32>(rgb, 1.0);
}
