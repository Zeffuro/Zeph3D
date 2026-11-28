@group(0) @binding(0) var source_depth: texture_depth_2d;
@group(0) @binding(1) var source_motion: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let points = array(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3));
    return vec4f(points[i], 0, 1);
}

struct Inputs {
    @location(0) reverse_depth: f32,
    @location(1) previous_from_current: vec2f,
}

@fragment
fn fs(@builtin(position) pixel: vec4f) -> Inputs {
    let p = vec2i(pixel.xy);
    return Inputs(textureLoad(source_depth, p, 0), textureLoad(source_motion, p, 0).xy);
}
