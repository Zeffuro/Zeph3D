fn ao_sample(pixel: vec2i, extent: vec2i) -> vec4f {
    let inside = all(vec2u(pixel) < vec2u(extent));
    let coord = select(vec2i(0), pixel, inside);
    let depth = textureLoad(surface_position, coord, 0).x;
    let uv = (vec2f(coord) + vec2f(0.5)) / vec2f(extent);
    let clip = vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), depth, 1.0);
    let p = lighting.sky_matrix * clip;
    let valid = inside && depth > 0.0 && p.w > 0.0;
    return vec4f(p.xyz / select(1.0, p.w, valid), select(0.0, 1.0, valid));
}

@fragment
fn fs_hdr_surface_depth(vertex: HdrMaterialVertex, @builtin(front_facing) front: bool) -> @location(0) f32 {
    hdr_coverage(vertex.uv, vertex.color.a, vec3f(vertex.flags_metallic.xy, vertex.scale_cutoff.y), front);
    return vertex.clip.z;
}
