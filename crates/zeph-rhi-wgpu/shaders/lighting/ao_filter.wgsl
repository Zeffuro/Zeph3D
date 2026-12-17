@group(2) @binding(1) var resolved_ao: texture_2d<f32>;

// Store a 7+7 bit octahedral normal in the positive, normal half-float range.
// Zero remains the empty surface marker.
fn encode_receiver(n: vec3f) -> f32 {
    let p = n.xy / max(dot(abs(n), vec3f(1.0)), 1e-10);
    let fold = (1.0 - abs(p.yx)) * select(vec2f(-1.0), vec2f(1.0), p >= vec2f(0.0));
    let bits = vec2u(round((select(p, fold, n.z < 0.0) * 0.5 + 0.5) * 127.0));
    return unpack2x16float(1024u + bits.x + (bits.y << 7u)).x;
}

fn ao_weight(tap: vec4f, p: vec3f, n: vec3f, tolerance: f32, radius: f32) -> f32 {
    let delta = tap.xyz - p;
    let plane = abs(dot(n, delta)) / tolerance;
    let span = dot(delta, delta) / (radius * radius);
    return select(0.0, max(0.0, 1.0 - max(plane, 4.0 * span)), tap.w > 0.0);
}

fn ambient_visibility(vertex: LitVertex) -> f32 {
    let pixel = vec2u(vertex.clip.xy);
    let p = vertex.position;
    let n = unit(vertex.normal);
    let radius = lighting.ao.settings.x;
    let tolerance = 0.025 * radius + 0.0006 * dot(abs(p), abs(n));
    let base = pixel / vec2u(AO_SCALE);
    let a = textureLoad(resolved_ao, base, 0);
    let wa = ao_weight(a, p, n, tolerance, radius);
    if AO_SCALE == 1u {
        if wa > 0.1 { return a.w - 1.0; }
    } else {
        let edge = textureDimensions(resolved_ao) - 1u;
        let next = min(base + (pixel & vec2u(1u)), edge);
        let b = textureLoad(resolved_ao, vec2u(next.x, base.y), 0);
        let c = textureLoad(resolved_ao, vec2u(base.x, next.y), 0);
        let d = textureLoad(resolved_ao, next, 0);
        let w = vec4f(wa, ao_weight(b,p,n,tolerance,radius),
            ao_weight(c,p,n,tolerance,radius), ao_weight(d,p,n,tolerance,radius));
        let total = dot(w, vec4f(1.0));
        if total > 0.1 {
            return dot(w, vec4f(a.w,b.w,c.w,d.w) - 1.0) / total;
        }
        // Uncovered MSAA samples must not inherit occlusion from another surface.
        return 1.0;
    }
    return inline_ambient_visibility(vertex);
}
