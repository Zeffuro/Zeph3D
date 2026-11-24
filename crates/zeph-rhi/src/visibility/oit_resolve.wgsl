@vertex
fn vs_oit_resolve(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4f {
    let corner = vec2f(f32(vertex & 1u), f32(vertex >> 1u));
    return vec4f(corner * 4.0 - 1.0, 0.0, 1.0);
}

fn composite_oit(opaque: vec4f, accumulated: vec4f, optical_depth: f32) -> vec4f {
    if optical_depth <= 0.0 {
        return opaque;
    }
    let transmittance = select(exp2(-optical_depth), 0.0, optical_depth >= 16.0);
    let finite = min(accumulated, vec4f(65504.0));
    let color = finite.rgb / max(finite.a, 0.00001);
    let alpha = 1.0 - transmittance * (1.0 - opaque.a);
    return vec4f(mix(color, opaque.rgb, transmittance), alpha);
}
