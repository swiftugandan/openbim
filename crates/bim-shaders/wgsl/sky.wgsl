@group(0) @binding(1)
var color_tex: texture_2d<f32>;

@fragment
fn fs_sky(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let dims_f = max(vec2<f32>(textureDimensions(color_tex, 0)), vec2<f32>(1.0));
    let uv = clamp(frag_coord.xy / dims_f, vec2<f32>(0.0), vec2<f32>(1.0));
    return vec4<f32>(sky_color_srgb(uv), 1.0);
}
