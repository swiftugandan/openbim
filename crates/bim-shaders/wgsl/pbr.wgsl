struct MaterialSample {
    base_color: vec4<f32>,
    pbr: vec4<f32>, // x = roughness, y = metallic, z = transmission, w = hatch
    tex: vec4<f32>, // x = texture_id, y = texture_scale, z = 0, w = 0
};

@group(0) @binding(1)
var materials_tex: texture_2d<f32>;
@group(0) @binding(2)
var shadow_tex: texture_depth_2d;
@group(0) @binding(3)
var shadow_sampler: sampler_comparison;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) norm: vec3<f32>,
    @location(2) mat_id: u32,
    @location(3) c0: vec4<f32>,
    @location(4) c1: vec4<f32>,
    @location(5) c2: vec4<f32>,
    @location(6) c3: vec4<f32>,
    @location(7) id_val: u32,
    @location(8) inst_flags: u32,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_n: vec3<f32>,
    @location(2) view_n: vec3<f32>,
    @location(3) @interpolate(flat) id_val: u32,
    @location(4) @interpolate(flat) mat_id: u32,
    @location(5) @interpolate(flat) inst_flags: u32,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    let model = mat4x4<f32>(in.c0, in.c1, in.c2, in.c3);
    let wp = model * vec4<f32>(in.pos, 1.0);
    let wn = normalize((model * vec4<f32>(in.norm, 0.0)).xyz);
    let vn = normalize((u.view * vec4<f32>(wn, 0.0)).xyz);
    var out: VsOut;
    out.clip_pos = u.view_proj * wp;
    out.world_pos = wp.xyz;
    out.world_n = wn;
    out.view_n = vn;
    out.id_val = in.id_val;
    out.mat_id = in.mat_id;
    out.inst_flags = in.inst_flags;
    return out;
}

fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

fn hash22(p: vec2<f32>) -> vec2<f32> {
    var p3 = fract(vec3<f32>(p.xyx) * vec3<f32>(0.1031, 0.1030, 0.0973));
    p3 = p3 + dot(p3, p3.yzx + 33.33);
    return fract((p3.xx + p3.yz) * p3.zy);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let s = f * f * (3.0 - 2.0 * f);
    let a = hash12(i);
    let b = hash12(i + vec2<f32>(1.0, 0.0));
    let c = hash12(i + vec2<f32>(0.0, 1.0));
    let d = hash12(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}

fn aa_fade(fw: vec2<f32>, lo: f32, hi: f32) -> f32 {
    return 1.0 - smoothstep(lo, hi, max(fw.x, fw.y));
}

fn aa_seam(d: f32, lo: f32, hi: f32, fw: f32) -> f32 {
    let hw = 0.5 * max(fw, 0.0);
    return 1.0 - smoothstep(max(lo - hw, 0.0), hi + hw, d);
}

fn value_noise_aa(p: vec2<f32>, fw: vec2<f32>) -> f32 {
    let f = aa_fade(fw, 0.18, 0.58);
    if (f <= 0.001) {
        return 0.5;
    }
    return mix(0.5, value_noise(p), f);
}

fn fbm3_aa(p_in: vec2<f32>, fw_in: vec2<f32>) -> f32 {
    var p = p_in;
    var fw = fw_in;
    var v = 0.0;
    var a = 0.5;
    for (var i: i32 = 0; i < 3; i = i + 1) {
        v = v + a * value_noise_aa(p, fw);
        p = p * 2.03 + vec2<f32>(17.1, 31.7);
        fw = fw * 2.03;
        a = a * 0.5;
    }
    return v;
}

struct ProcSample {
    albedo: vec3<f32>,
    roughness: f32,
    height: f32,
    bump_aa: f32,
};

fn eval_procedural_2d(
    uv: vec2<f32>,
    fw: vec2<f32>,
    tex_id: u32,
    base_col: vec3<f32>,
    base_rough: f32,
) -> ProcSample {
    if (tex_id == 1u) {
        // 1: Running-bond brick (4 x 11 courses per 0.85m tile) with fwidth AA.
        let grid = vec2<f32>(4.0, 11.0);
        let cell_fw = fw * grid;
        let cell_detail = aa_fade(cell_fw, 0.14, 0.44);
        let bump_aa = aa_fade(cell_fw, 0.08, 0.28);
        let row_f = floor(uv.y * grid.y);
        let stagger = select(0.0, 0.5, fract(row_f * 0.5) > 0.25);
        let bp = vec2<f32>(uv.x * grid.x + stagger, uv.y * grid.y);
        let bid = floor(bp);
        let cell = fract(bp);
        let rnd = hash22(bid);
        let jitter = (value_noise_aa(uv * 36.0, fw * 36.0) - 0.5) * 0.012;
        let edge_u = min(cell.x, 1.0 - cell.x) + jitter * 0.45;
        let edge_v = min(cell.y, 1.0 - cell.y) + jitter;
        let mortar_u = aa_seam(edge_u, 0.022, 0.036, cell_fw.x);
        let mortar_v = aa_seam(edge_v, 0.065, 0.092, cell_fw.y);
        let avg_mortar = 0.058 + 0.157 - 0.058 * 0.157;
        let mortar = mix(avg_mortar, clamp(max(mortar_u, mortar_v), 0.0, 1.0), cell_detail);
        let grain = fbm3_aa(uv * 22.0 + rnd * 5.7, fw * 22.0);
        let val = 0.78 + 0.38 * rnd.x;
        let warm = (rnd.y - 0.5) * 0.18;
        let brick_mul = val * vec3<f32>(1.0 + warm, 1.0 - warm * 0.35, 1.0 - warm * 0.65) * (0.88 + 0.24 * grain);
        let brick_col = mix(base_col * 0.97, base_col * brick_mul, cell_detail);
        let mortar_base = vec3<f32>(0.42, 0.40, 0.36);
        let mortar_col = mix(mortar_base, mortar_base * (0.86 + 0.28 * fbm3_aa(uv * 16.0, fw * 16.0)), cell_detail);
        let r_brick = mix(clamp(base_rough - 0.04, 0.45, 0.96), clamp(base_rough - 0.04 + (rnd.x - 0.5) * 0.10, 0.45, 0.96), cell_detail);
        return ProcSample(
            mix(brick_col, mortar_col, mortar),
            mix(r_brick, 0.96, mortar),
            (1.0 - mortar) * (0.82 + 0.18 * grain),
            bump_aa,
        );
    }
    if (tex_id == 2u) {
        // 2: Overlapping coursed roof slates with riven cleavage & fwidth AA.
        let grid = vec2<f32>(3.0, 5.0);
        let cell_fw = fw * grid;
        let cell_detail = aa_fade(cell_fw, 0.14, 0.44);
        let bump_aa = aa_fade(cell_fw, 0.08, 0.28);
        let row_f = floor(uv.y * grid.y);
        let stagger = select(0.0, 0.5, fract(row_f * 0.5) > 0.25);
        let sp = vec2<f32>(uv.x * grid.x + stagger, uv.y * grid.y);
        let sid = floor(sp);
        let cell = fract(sp);
        let rnd = hash22(sid);
        let seam_u = aa_seam(min(cell.x, 1.0 - cell.x), 0.012, 0.026, cell_fw.x);
        let seam_v = aa_seam(cell.y, 0.020, 0.055, cell_fw.y);
        let avg_seam = 0.038 + 0.0375 - 0.038 * 0.0375;
        let seam = mix(avg_seam, clamp(max(seam_u, seam_v), 0.0, 1.0), cell_detail);
        let cleave = fbm3_aa(vec2<f32>(uv.x * 9.0, uv.y * 38.0) + rnd * 11.3, vec2<f32>(fw.x * 9.0, fw.y * 38.0));
        let val = 0.72 + 0.52 * rnd.x;
        let tint = vec3<f32>(0.96 + rnd.y * 0.08, 0.97 + rnd.y * 0.04, 1.00 + rnd.y * 0.10);
        let raw_col = base_col * val * tint * (0.84 + 0.30 * cleave);
        let mean_col = base_col * 0.98 * vec3<f32>(1.00, 0.99, 1.05) * 0.99;
        let col = mix(mean_col, raw_col, cell_detail) * (1.0 - seam * 0.50);
        let h = (0.28 + 0.62 * (1.0 - cell.y) + 0.10 * cleave) * (1.0 - seam * 0.85);
        return ProcSample(
            col,
            clamp(base_rough + ((rnd.x - 0.5) * 0.24 + (cleave - 0.5) * 0.12) * cell_detail + seam * 0.22, 0.30, 0.96),
            h,
            bump_aa,
        );
    }
    if (tex_id == 3u) {
        // 3: Timber planks with elongated directional grain & fwidth AA.
        let planks = 6.0;
        let cell_fw = vec2<f32>(fw.x * 0.5, fw.y * planks);
        let cell_detail = aa_fade(cell_fw, 0.14, 0.44);
        let bump_aa = aa_fade(cell_fw, 0.08, 0.28);
        let py = uv.y * planks;
        let row_f = floor(py);
        let cell_y = fract(py);
        let butt_shift = hash12(vec2<f32>(row_f, 3.7)) * 3.0;
        let px = uv.x * 0.5 + butt_shift;
        let col_f = floor(px);
        let cell_x = fract(px);
        let rnd = hash22(vec2<f32>(col_f, row_f));
        let seam_y = aa_seam(min(cell_y, 1.0 - cell_y), 0.018, 0.042, cell_fw.y);
        let seam_x = aa_seam(min(cell_x, 1.0 - cell_x), 0.004, 0.010, cell_fw.x);
        let avg_seam = 0.06 + 0.014 - 0.06 * 0.014;
        let seam = mix(avg_seam, clamp(max(seam_y, seam_x), 0.0, 1.0), cell_detail);
        let g = fbm3_aa(vec2<f32>(uv.x * 3.2, uv.y * 44.0) + rnd * 19.3, vec2<f32>(fw.x * 3.2, fw.y * 44.0));
        let ring_aa = 1.0 - smoothstep(0.18, 0.52, cell_fw.y);
        let rings = mix(0.5, 0.5 + 0.5 * sin(py * 6.2 + g * 5.2 + rnd.y * 6.28318), ring_aa);
        let fiber = value_noise_aa(vec2<f32>(uv.x * 6.0, uv.y * 120.0) + rnd * 7.1, vec2<f32>(fw.x * 6.0, fw.y * 120.0));
        let grain = 0.55 * rings + 0.45 * fiber;
        let delta = grain - 0.5;
        let tone = mix(0.94, 0.78 + 0.32 * rnd.x, cell_detail);
        let warm_shift = vec3<f32>(1.0 + delta * 0.24, 1.0 + delta * 0.07, 1.0 - delta * 0.18);
        return ProcSample(
            base_col * tone * warm_shift * (1.0 - seam * 0.52),
            clamp(base_rough + delta * 0.20 + (rnd.y - 0.5) * 0.10 * cell_detail + seam * 0.24, 0.25, 0.96),
            (0.76 + 0.24 * grain) * (1.0 - seam * 0.90),
            bump_aa,
        );
    }
    if (tex_id == 4u) {
        // 4: Cast concrete with formwork joints, aggregate speckle & fwidth AA.
        let joint_fw = vec2<f32>(fw.x, fw.y * 2.0);
        let joint_detail = aa_fade(joint_fw, 0.14, 0.46);
        let bump_aa = aa_fade(joint_fw, 0.08, 0.30);
        let macro_n = fbm3_aa(uv * 2.1, fw * 2.1);
        let speckle = value_noise_aa(uv * 36.0, fw * 36.0) * 0.62 + value_noise_aa(uv * 88.0, fw * 88.0) * 0.38;
        let form_u = aa_seam(min(fract(uv.x), 1.0 - fract(uv.x)), 0.004, 0.011, joint_fw.x);
        let form_v = aa_seam(min(fract(uv.y * 2.0), 1.0 - fract(uv.y * 2.0)), 0.005, 0.014, joint_fw.y);
        let avg_joint = 0.015 + 0.019 - 0.015 * 0.019;
        let joint = mix(avg_joint, clamp(max(form_u, form_v), 0.0, 1.0), joint_detail);
        let shade = (0.80 + 0.34 * macro_n) * (0.90 + 0.20 * speckle) * (1.0 - joint * 0.16);
        return ProcSample(
            base_col * shade,
            clamp(base_rough + (macro_n - 0.5) * 0.16 + (speckle - 0.5) * 0.12, 0.55, 0.98),
            0.55 * macro_n + 0.35 * speckle + 0.10 - joint * 0.30,
            bump_aa,
        );
    }
    if (tex_id == 5u) {
        // 5: Subtle stucco/plaster trowel micro-grain with fwidth AA.
        let trowel = fbm3_aa(uv * 3.0, fw * 3.0);
        let micro = value_noise_aa(uv * 44.0, fw * 44.0);
        let bump_aa = aa_fade(fw * 3.0, 0.12, 0.42);
        let shade = 0.93 + 0.08 * trowel + 0.05 * micro;
        return ProcSample(
            base_col * shade,
            clamp(base_rough + (micro - 0.5) * 0.08, 0.72, 0.98),
            0.45 * trowel + 0.55 * micro,
            bump_aa,
        );
    }
    if (tex_id == 6u) {
        // 6: Organic turf grass dapple and fine blade variation with fwidth AA.
        let turf_patch = fbm3_aa(uv * 2.4, fw * 2.4);
        let clump = fbm3_aa(uv * 11.0 + vec2<f32>(5.2, 1.3), fw * 11.0);
        let blade = value_noise_aa(uv * 56.0, fw * 56.0);
        let bump_aa = aa_fade(fw * 11.0, 0.12, 0.42);
        let bot = vec3<f32>(0.76 + turf_patch * 0.46, 0.84 + clump * 0.38, 0.66 + turf_patch * 0.24);
        let micro = 0.80 + 0.38 * blade;
        return ProcSample(
            base_col * bot * micro,
            clamp(0.86 + (1.0 - clump) * 0.12, 0.80, 0.99),
            0.35 * clump + 0.65 * blade,
            bump_aa,
        );
    }
    // 7: Ceramic/terracotta tile grid with crisp grout lines & fwidth AA.
    let grid = vec2<f32>(2.0, 2.0);
    let cell_fw = fw * grid;
    let cell_detail = aa_fade(cell_fw, 0.14, 0.44);
    let bump_aa = aa_fade(cell_fw, 0.08, 0.28);
    let tp = uv * grid;
    let tid = floor(tp);
    let cell = fract(tp);
    let rnd = hash22(tid);
    let edge = min(min(cell.x, 1.0 - cell.x), min(cell.y, 1.0 - cell.y));
    let grout_raw = aa_seam(edge, 0.022, 0.036, max(cell_fw.x, cell_fw.y));
    let avg_grout = 0.058 * 2.0 - 0.058 * 0.058;
    let grout = mix(avg_grout, grout_raw, cell_detail);
    let pillow = smoothstep(0.022, 0.09, edge);
    let glz = value_noise_aa(uv * 14.0 + rnd * 9.1, fw * 14.0);
    let tile_raw = base_col * (0.86 + 0.28 * rnd.x) * (0.93 + 0.14 * glz)
        * vec3<f32>(1.0 + (rnd.y - 0.5) * 0.07, 1.0, 1.0 - (rnd.y - 0.5) * 0.07);
    let tile_col = mix(base_col, tile_raw, cell_detail);
    let grout_base = vec3<f32>(0.44, 0.43, 0.41);
    let grout_col = mix(grout_base, grout_base * (0.90 + 0.20 * value_noise_aa(uv * 32.0, fw * 32.0)), cell_detail);
    let r_tile = mix(clamp(base_rough - 0.14, 0.18, 0.90), clamp(base_rough - 0.14 + (rnd.x - 0.5) * 0.08, 0.18, 0.90), cell_detail);
    return ProcSample(
        mix(tile_col, grout_col, grout),
        mix(r_tile, 0.94, grout),
        (0.75 + 0.25 * pillow) * (1.0 - grout),
        bump_aa,
    );
}

struct TriplanarSample {
    albedo: vec3<f32>,
    roughness: f32,
    normal: vec3<f32>,
};

fn sample_triplanar(
    world_pos: vec3<f32>,
    fw_wp: vec3<f32>,
    n: vec3<f32>,
    tex_id: u32,
    tex_scale: f32,
    base_col: vec3<f32>,
    base_rough: f32,
    cam_dist: f32,
) -> TriplanarSample {
    let scale = max(tex_scale, 0.05);
    let an = max(abs(n), vec3<f32>(1e-5));
    let p4 = (an * an) * (an * an);
    let w = p4 / max(p4.x + p4.y + p4.z, 1e-5);
    let eps = 0.008;
    let bump_gain = select(
        select(
            select(
                select(
                    select(
                        select(1.10, 0.95, tex_id == 6u),
                        0.32,
                        tex_id == 5u,
                    ),
                    0.75,
                    tex_id == 4u,
                ),
                0.85,
                tex_id == 3u,
            ),
            1.15,
            tex_id == 2u,
        ),
        1.45,
        tex_id == 1u,
    );
    let detail_fade = 1.0 - smoothstep(18.0, 58.0, cam_dist);

    var acc_col = vec3<f32>(0.0);
    var acc_rough = 0.0;
    var acc_pert = vec3<f32>(0.0);

    if (w.x > 0.01) {
        let uv = vec2<f32>(world_pos.y, world_pos.z) / scale;
        let fw = max(vec2<f32>(fw_wp.y, fw_wp.z) / scale, vec2<f32>(1e-5));
        let s0 = eval_procedural_2d(uv, fw, tex_id, base_col, base_rough);
        let sx = eval_procedural_2d(uv + vec2<f32>(eps, 0.0), fw, tex_id, base_col, base_rough).height - s0.height;
        let sy = eval_procedural_2d(uv + vec2<f32>(0.0, eps), fw, tex_id, base_col, base_rough).height - s0.height;
        acc_col = acc_col + s0.albedo * w.x;
        acc_rough = acc_rough + s0.roughness * w.x;
        acc_pert = acc_pert + vec3<f32>(0.0, -sx, -sy) * (w.x * s0.bump_aa);
    }
    if (w.y > 0.01) {
        let uv = vec2<f32>(world_pos.x, world_pos.z) / scale;
        let fw = max(vec2<f32>(fw_wp.x, fw_wp.z) / scale, vec2<f32>(1e-5));
        let s0 = eval_procedural_2d(uv, fw, tex_id, base_col, base_rough);
        let sx = eval_procedural_2d(uv + vec2<f32>(eps, 0.0), fw, tex_id, base_col, base_rough).height - s0.height;
        let sy = eval_procedural_2d(uv + vec2<f32>(0.0, eps), fw, tex_id, base_col, base_rough).height - s0.height;
        acc_col = acc_col + s0.albedo * w.y;
        acc_rough = acc_rough + s0.roughness * w.y;
        acc_pert = acc_pert + vec3<f32>(-sx, 0.0, -sy) * (w.y * s0.bump_aa);
    }
    if (w.z > 0.01) {
        let uv = vec2<f32>(world_pos.x, world_pos.y) / scale;
        let fw = max(vec2<f32>(fw_wp.x, fw_wp.y) / scale, vec2<f32>(1e-5));
        let s0 = eval_procedural_2d(uv, fw, tex_id, base_col, base_rough);
        let sx = eval_procedural_2d(uv + vec2<f32>(eps, 0.0), fw, tex_id, base_col, base_rough).height - s0.height;
        let sy = eval_procedural_2d(uv + vec2<f32>(0.0, eps), fw, tex_id, base_col, base_rough).height - s0.height;
        acc_col = acc_col + s0.albedo * w.z;
        acc_rough = acc_rough + s0.roughness * w.z;
        acc_pert = acc_pert + vec3<f32>(-sx, -sy, 0.0) * (w.z * s0.bump_aa);
    }

    let n_pert = normalize(n + acc_pert * (bump_gain * detail_fade));
    return TriplanarSample(clamp(acc_col, vec3<f32>(0.0), vec3<f32>(1.0)), clamp(acc_rough, 0.05, 1.0), n_pert);
}

fn distribution_ggx(ndh: f32, roughness: f32) -> f32 {
    let a = max(roughness * roughness, 0.002);
    let a2 = a * a;
    let denom = ndh * ndh * (a2 - 1.0) + 1.0;
    return a2 / max(PI * denom * denom, 1e-6);
}

fn geometry_schlick_ggx(ndv: f32, roughness: f32) -> f32 {
    let r = roughness + 1.0;
    let k = (r * r) * 0.125;
    return ndv / max(ndv * (1.0 - k) + k, 1e-5);
}

fn geometry_smith(ndv: f32, ndl: f32, roughness: f32) -> f32 {
    return geometry_schlick_ggx(ndv, roughness) * geometry_schlick_ggx(ndl, roughness);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    let t = clamp(1.0 - cos_theta, 0.0, 1.0);
    let t2 = t * t;
    return f0 + (vec3<f32>(1.0) - f0) * (t2 * t2 * t);
}

fn sample_shadow_pcf(world_pos: vec3<f32>, n: vec3<f32>, ndl: f32) -> f32 {
    if (u.sun_dir.w < 0.5) {
        return 1.0;
    }
    let offset = max(0.025, 0.05 * (1.0 - ndl));
    let lpos = u.shadow_view_proj * vec4<f32>(world_pos + n * offset, 1.0);
    if (abs(lpos.w) < 1e-6) {
        return 1.0;
    }
    let lndc = lpos.xyz / lpos.w;
    let suv = vec2<f32>(lndc.x * 0.5 + 0.5, 0.5 - lndc.y * 0.5);
    if (suv.x < 0.0 || suv.x > 1.0 || suv.y < 0.0 || suv.y > 1.0 || lndc.z < 0.0 || lndc.z > 1.0) {
        return 1.0;
    }
    let texel = u.mode.z;
    var vis = 0.0;
    for (var dy: i32 = -1; dy <= 1; dy = dy + 1) {
        for (var dx: i32 = -1; dx <= 1; dx = dx + 1) {
            let uv = suv + vec2<f32>(f32(dx), f32(dy)) * texel;
            vis = vis + textureSampleCompareLevel(shadow_tex, shadow_sampler, uv, lndc.z - 0.0012);
        }
    }
    return vis / 9.0;
}

fn get_material(mat_id: u32) -> MaterialSample {
    let dims = textureDimensions(materials_tex, 0);
    let max_row = max(i32(dims.y) - 1, 0);
    let row = clamp(i32(mat_id), 0, max_row);
    let base_color = textureLoad(materials_tex, vec2<i32>(0, row), 0);
    let pbr = textureLoad(materials_tex, vec2<i32>(1, row), 0);
    let tex = textureLoad(materials_tex, vec2<i32>(2, row), 0);
    return MaterialSample(base_color, pbr, tex);
}

fn eval_pbr_rgb(
    world_pos: vec3<f32>,
    n_geom: vec3<f32>,
    fw_wp: vec3<f32>,
    mat_id: u32,
    inst_flags: u32,
    site_fade: f32,
) -> vec3<f32> {
    let mat = get_material(mat_id);
    let style = u.mode.x;
    let is_presentation = u.mode.y > 0.5;
    let cam_vec = u.cam_pos.xyz - world_pos;
    let cam_dist = length(cam_vec);
    let v = cam_vec / max(cam_dist, 1e-5);

    var albedo = mat.base_color.rgb;
    var roughness = clamp(mat.pbr.x, 0.05, 1.0);
    var metallic = clamp(mat.pbr.y, 0.0, 1.0);
    var n = n_geom;
    let raw_tex_id = select(0u, u32(max(mat.tex.x + 0.5, 0.0)), style < 0.5);

    if (style > 0.5 && style < 1.5) {
        albedo = vec3<f32>(0.68, 0.65, 0.61);
        roughness = 0.90;
        metallic = 0.0;
    } else if (style >= 1.5) {
        albedo = vec3<f32>(0.88, 0.90, 0.93);
        roughness = 0.95;
        metallic = 0.0;
    } else if (raw_tex_id >= 1u && raw_tex_id <= 7u) {
        let s = sample_triplanar(world_pos, fw_wp, n_geom, raw_tex_id, mat.tex.y, albedo, roughness, cam_dist);
        albedo = s.albedo;
        roughness = s.roughness;
        n = s.normal;
    }

    if ((inst_flags & ENTITY_FLAG_PHASE_DEMOLISHED) != 0u && style < 1.5) {
        albedo = mix(albedo, vec3<f32>(0.62, 0.36, 0.32), 0.45);
    }

    let ndv = max(dot(n, v), 0.001);
    let sun_dir = normalize(u.sun_dir.xyz);
    let fill_dir = normalize(vec3<f32>(-sun_dir.x, -sun_dir.y, max(0.35, sun_dir.z * 0.85)));
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);

    let ndl_sun = max(dot(n, sun_dir), 0.0);
    let ndl_geom = max(dot(n_geom, sun_dir), 0.0);
    let h_sun = normalize(sun_dir + v);
    let d_sun = distribution_ggx(max(dot(n, h_sun), 0.0), roughness);
    let g_sun = geometry_smith(ndv, ndl_sun, roughness);
    let f_sun = fresnel_schlick(max(dot(h_sun, v), 0.0), f0);
    let spec_sun = (d_sun * g_sun * f_sun) / max(4.0 * ndv * max(ndl_sun, 0.001), 1e-4);
    let kd_sun = (vec3<f32>(1.0) - f_sun) * (1.0 - metallic);
    let sun_radiance = vec3<f32>(1.28, 1.22, 1.12);
    let shadow = select(1.0, sample_shadow_pcf(world_pos, n_geom, ndl_geom), ndl_geom > 0.0);
    let lo_sun = (kd_sun * albedo + spec_sun * 0.35) * sun_radiance * ndl_sun * shadow;

    let ndl_fill = max(dot(n, fill_dir), 0.0);
    let h_fill = normalize(fill_dir + v);
    let d_fill = distribution_ggx(max(dot(n, h_fill), 0.0), roughness);
    let g_fill = geometry_smith(ndv, ndl_fill, roughness);
    let f_fill = fresnel_schlick(max(dot(h_fill, v), 0.0), f0);
    let spec_fill = (d_fill * g_fill * f_fill) / max(4.0 * ndv * max(ndl_fill, 0.001), 1e-4);
    let kd_fill = (vec3<f32>(1.0) - f_fill) * (1.0 - metallic);
    let fill_radiance = vec3<f32>(0.30, 0.34, 0.42);
    let lo_fill = (kd_fill * albedo + spec_fill * 0.22) * fill_radiance * ndl_fill;

    var lo_lights = vec3<f32>(0.0);
    let lcount = u32(max(u.light_info.x, 0.0));
    if (is_presentation && style < 0.5 && lcount > 0u) {
        for (var li: u32 = 0u; li < lcount; li = li + 1u) {
            let lp = u.point_lights[li];
            let to_l = lp.xyz - world_pos;
            let dist2 = dot(to_l, to_l);
            let range = 8.0;
            if (dist2 < range * range) {
                let dist = sqrt(max(dist2, 1e-4));
                let ldir = to_l / dist;
                let ndl_l = max(dot(n, ldir), 0.0);
                if (ndl_l > 0.0) {
                    let dr = dist / range;
                    let dr2 = dr * dr;
                    let win = clamp(1.0 - dr2 * dr2, 0.0, 1.0);
                    let atten = (win * win) / (0.65 + 0.35 * dist2);
                    let h_l = normalize(ldir + v);
                    let d_l = distribution_ggx(max(dot(n, h_l), 0.0), roughness);
                    let g_l = geometry_smith(ndv, ndl_l, roughness);
                    let f_l = fresnel_schlick(max(dot(h_l, v), 0.0), f0);
                    let spec_l = (d_l * g_l * f_l) / max(4.0 * ndv * max(ndl_l, 0.001), 1e-4);
                    let kd_l = (vec3<f32>(1.0) - f_l) * (1.0 - metallic);
                    let lum_rad = vec3<f32>(1.0, 0.84, 0.64) * (1.15 * lp.w * atten);
                    lo_lights = lo_lights + (kd_l * albedo + spec_l * 0.20) * lum_rad * ndl_l;
                }
            }
        }
    }

    let hemi_t = clamp(0.5 * n.z + 0.5, 0.0, 1.0);
    let hemi_light = mix(vec3<f32>(0.26, 0.24, 0.20), vec3<f32>(0.44, 0.49, 0.58), hemi_t);
    let f_env = fresnel_schlick(ndv, f0);
    let kd_env = (vec3<f32>(1.0) - f_env) * (1.0 - metallic);
    let refl_dir = reflect(-v, n);
    let env_col = sky_color_linear(refl_dir, sun_dir);
    let refl_weight = 1.0 - roughness * 0.65;
    let ambient = kd_env * albedo * hemi_light + f_env * mix(env_col, albedo * 0.95, metallic * 0.55) * refl_weight * 0.65;

    let color = ambient + lo_sun + lo_fill + lo_lights;
    var srgb = linear_to_srgb(aces_filmic(color));
    if (style >= 1.5) {
        let flat_l = clamp(0.76 + 0.14 * ndl_sun + 0.08 * hemi_t, 0.72, 1.0);
        srgb = linear_to_srgb(aces_filmic(vec3<f32>(0.88, 0.90, 0.93) * flat_l));
    }

    if ((inst_flags & ENTITY_FLAG_SELECTED) != 0u && style < 1.5) {
        srgb = mix(srgb, vec3<f32>(0.20, 0.55, 0.95), 0.18);
    }

    if (site_fade > 0.0 && style < 1.5) {
        let sky_srgb = sky_color_srgb_dir(-v, u.mode.w, sun_dir);
        srgb = mix(srgb, sky_srgb, site_fade);
    } else if (site_fade > 0.0) {
        let tech_bg = mix(vec3<f32>(0.94, 0.95, 0.97), vec3<f32>(0.88, 0.91, 0.95), clamp((-v.z) * 0.5 + 0.5, 0.0, 1.0));
        srgb = mix(srgb, tech_bg, site_fade);
    }
    return srgb;
}

struct MrtOut {
    @location(0) color: vec4<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) id: vec4<u32>,
};

@fragment
fn fs_geom_mrt(in: VsOut) -> MrtOut {
    let fw_wp = fwidth(in.world_pos);
    clip_section_box(in.world_pos);
    let wn_g = normalize(in.world_n);
    clip_site_skirt_unclipped(wn_g, in.inst_flags);
    let site_fade = site_horizon_fade_factor(in.world_pos, wn_g, in.inst_flags);
    if (site_fade >= 0.999) {
        discard;
    }
    let rgb = eval_pbr_rgb(in.world_pos, wn_g, fw_wp, in.mat_id, in.inst_flags, site_fade);
    let id = select(in.id_val, 0u, site_fade > 0.65);
    var out: MrtOut;
    out.color = vec4<f32>(rgb, 1.0);
    out.normal = vec4<f32>(normalize(in.view_n) * 0.5 + 0.5, 1.0);
    out.id = vec4<u32>(id & 255u, (id >> 8u) & 255u, (id >> 16u) & 255u, 255u);
    return out;
}

@fragment
fn fs_color_only(in: VsOut) -> @location(0) vec4<f32> {
    let fw_wp = fwidth(in.world_pos);
    clip_section_box(in.world_pos);
    let wn_g = normalize(in.world_n);
    clip_site_skirt_unclipped(wn_g, in.inst_flags);
    let site_fade = site_horizon_fade_factor(in.world_pos, wn_g, in.inst_flags);
    if (site_fade >= 0.999) {
        discard;
    }
    let rgb = eval_pbr_rgb(in.world_pos, wn_g, fw_wp, in.mat_id, in.inst_flags, site_fade);
    return vec4<f32>(rgb, 1.0);
}

struct GbufOut {
    @location(0) normal: vec4<f32>,
    @location(1) id: vec4<u32>,
};

@fragment
fn fs_gbuffer(in: VsOut) -> GbufOut {
    clip_section_box(in.world_pos);
    let wn_g = normalize(in.world_n);
    clip_site_skirt_unclipped(wn_g, in.inst_flags);
    let site_fade = site_horizon_fade_factor(in.world_pos, wn_g, in.inst_flags);
    if (site_fade >= 0.999) {
        discard;
    }
    let id = select(in.id_val, 0u, site_fade > 0.65);
    var out: GbufOut;
    out.normal = vec4<f32>(normalize(in.view_n) * 0.5 + 0.5, 1.0);
    out.id = vec4<u32>(id & 255u, (id >> 8u) & 255u, (id >> 16u) & 255u, 255u);
    return out;
}

@fragment
fn fs_glass(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    clip_section_box(in.world_pos);
    let mat = get_material(in.mat_id);
    let n = select(-normalize(in.world_n), normalize(in.world_n), front);
    let v = normalize(u.cam_pos.xyz - in.world_pos);
    let ndv = max(dot(n, v), 0.001);
    let sun_dir = normalize(u.sun_dir.xyz);
    let h = normalize(sun_dir + v);
    let roughness = clamp(mat.pbr.x, 0.04, 0.6);
    let transmission = clamp(mat.pbr.z, 0.0, 1.0);
    let f = 0.04 + 0.96 * pow(1.0 - ndv, 5.0);
    let refl_sky = sky_color_linear(reflect(-v, n), sun_dir);
    let spec = distribution_ggx(max(dot(n, h), 0.0), roughness) * 0.25;
    let tint = mat.base_color.rgb;
    var col = mix(tint * 0.85, refl_sky, 0.35 + f * 0.55) + vec3<f32>(1.0, 0.98, 0.94) * spec;
    var alpha = clamp((1.0 - transmission * 0.82) * mat.base_color.a + f * 0.18, 0.10, 0.92);
    if (u.mode.x > 0.5 && u.mode.x < 1.5) {
        col = vec3<f32>(0.72, 0.74, 0.76);
        alpha = 0.30;
    } else if (u.mode.x >= 1.5) {
        col = vec3<f32>(0.68, 0.82, 0.92);
        alpha = 0.24;
    }
    return vec4<f32>(linear_to_srgb(aces_filmic(col)), alpha);
}
