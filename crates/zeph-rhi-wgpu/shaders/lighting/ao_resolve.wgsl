@group(0) @binding(2) var ao_output: texture_storage_2d<rgba16float, write>;

fn receiver_normal(value: f32) -> vec3f {
    let code = (pack2x16float(vec2f(value, 0.0)) & 65535u) - 1024u;
    let xy = vec2f(vec2u(code & 127u, code >> 7u)) * (2.0 / 127.0) - 1.0;
    let z = 1.0 - abs(xy.x) - abs(xy.y);
    let unfolded = xy + select(vec2f(-1.0), vec2f(1.0), xy < vec2f(0.0)) * max(-z, 0.0);
    return unit(vec3f(unfolded, z));
}

@compute @workgroup_size(8, 8)
fn resolve_ao(@builtin(global_invocation_id) id: vec3u) {
    if any(id.xy >= textureDimensions(ao_output)) { return; }
    let pixel = min(id.xy * AO_SCALE, textureDimensions(surface_position) - 1u);
    let center = textureLoad(surface_position, pixel, 0);
    if center.w == 0.0 {
        textureStore(ao_output, id.xy, vec4f(0.0));
        return;
    }
    var vertex: LitVertex;
    vertex.clip = vec4f(vec2f(pixel) + 0.5, 0.0, 1.0);
    vertex.position = center.xyz;
    vertex.normal = receiver_normal(center.w);
    textureStore(ao_output, id.xy, vec4f(center.xyz, 1.0 + ambient_visibility(vertex)));
}
