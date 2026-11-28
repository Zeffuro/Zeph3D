fn clip_to_uv(ndc: vec2f) -> vec2f {
    return ndc * vec2f(0.5, -0.5) + 0.5;
}

fn depth_matches(
    depth: texture_depth_2d,
    ndc: vec3f,
    uv: vec2f,
    dx: vec3f,
    dy: vec3f,
    texel: vec2i,
) -> bool {
    let earlier = textureLoad(depth, texel, 0);
    // Compare on the reprojected triangle's depth plane at the previous texel center.
    let center = (vec2f(texel) + 0.5) / vec2f(textureDimensions(depth));
    let offset = (center - uv) * vec2f(2.0, -2.0);
    let determinant = dx.x * dy.y - dx.y * dy.x;
    var expected = ndc.z;
    if abs(determinant) > 1e-10 {
        let gradient = vec2f(dx.z * dy.y - dy.z * dx.y, dx.x * dy.z - dy.x * dx.z);
        expected += dot(gradient, offset) / determinant;
    }
    return earlier > 0.0 && abs(earlier - expected) <= 0.001;
}
