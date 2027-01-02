fn sky_color_linear(dir: vec3<f32>, sun_dir: vec3<f32>) -> vec3<f32> {
    let ndir = normalize(dir);
    let sdir = normalize(sun_dir);
    let elev = clamp(sdir.z, 0.0, 1.0);
    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);
    let horizon = mix(vec3<f32>(0.72, 0.78, 0.86), vec3<f32>(0.88, 0.56, 0.36), dusk * 0.55);
    let zenith = mix(vec3<f32>(0.24, 0.44, 0.76), vec3<f32>(0.14, 0.24, 0.48), dusk * 0.45);
    let ground = vec3<f32>(0.28, 0.27, 0.25);
    let sun_dot = max(dot(ndir, sdir), 0.0);
    let glow = vec3<f32>(1.0, 0.82, 0.55) * (pow(sun_dot, 16.0) * (0.08 + 0.30 * dusk));
    if (ndir.z >= 0.0) {
        return mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.65)) + glow;
    }
    return mix(horizon * 0.75, ground, clamp(-ndir.z * 2.5, 0.0, 1.0));
}

fn sky_color_srgb_dir(dir: vec3<f32>, has_site: f32, sun_dir: vec3<f32>) -> vec3<f32> {
    let ndir = normalize(dir);
    let sdir = normalize(sun_dir);
    let elev = clamp(sdir.z, 0.0, 1.0);
    let dusk = 1.0 - smoothstep(0.05, 0.38, elev);
    let horizon = mix(vec3<f32>(0.86, 0.90, 0.95), vec3<f32>(0.94, 0.78, 0.64), dusk * 0.55);
    let zenith = mix(vec3<f32>(0.50, 0.68, 0.88), vec3<f32>(0.36, 0.48, 0.72), dusk * 0.45);
    let ground = vec3<f32>(0.68, 0.71, 0.75);
    let sun_dot = max(dot(ndir, sdir), 0.0);
    let glow = vec3<f32>(1.0, 0.92, 0.78) * (pow(sun_dot, 12.0) * (0.04 + 0.14 * dusk));
    if (ndir.z >= 0.0) {
        return clamp(mix(horizon, zenith, pow(clamp(ndir.z, 0.0, 1.0), 0.7)) + glow, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    if (has_site > 0.5) {
        return clamp(horizon * 0.98 + glow * 0.35, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return clamp(mix(horizon * 0.96, ground, clamp(-ndir.z * 2.2, 0.0, 1.0)), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = x * 12.92;
    let hi = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, x <= vec3<f32>(0.0031308));
}

fn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {
    let x = max(x_in, vec3<f32>(0.0));
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}
