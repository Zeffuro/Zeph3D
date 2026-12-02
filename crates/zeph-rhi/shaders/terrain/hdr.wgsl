
fn painted_surface(input: LitVertex) -> LitVertex {
    var output = input;
    output.albedo_metallic = vec4f(terrain_albedo(input.albedo_metallic.rgb, input.position.xz),
                                  input.albedo_metallic.w);
    return output;
}

@fragment
fn fs_terrain(input: LitVertex) -> @location(0) vec4f {
    return shade(painted_surface(input), 1.0);
}

@fragment
fn fs_terrain_ao(input: LitVertex) -> @location(0) vec4f {
    return shade(painted_surface(input), ambient_visibility(input));
}

@fragment
fn fs_terrain_ao_depth(input: LitVertex) -> @location(0) vec4f {
    let surface = painted_surface(input);
    if hidden_by_opaque_surface(input.clip) {
        return vec4f(0, 0, 0, 1);
    }
    return shade(surface, ambient_visibility(input));
}
