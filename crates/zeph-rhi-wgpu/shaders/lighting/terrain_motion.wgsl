@fragment
fn fs_hdr_static_terrain_motion(vertex: LitVertex) -> TemporalRaster {
    return TemporalRaster(shade(painted_surface(vertex), 1.0), static_hdr_motion(vertex));
}

@fragment
fn fs_hdr_static_terrain_motion_ao(vertex: LitVertex) -> TemporalRaster {
    return TemporalRaster(shade(painted_surface(vertex), ambient_visibility(vertex)), static_hdr_motion(vertex));
}

@fragment
fn fs_hdr_flat_terrain_motion(vertex: FlatMotionVertex) -> TemporalRaster {
    let surface = painted_surface(flat_motion_surface(vertex));
    return TemporalRaster(shade(surface, 1.0), flat_hdr_motion(vertex));
}

@fragment
fn fs_hdr_flat_terrain_motion_ao(vertex: FlatMotionVertex) -> TemporalRaster {
    let surface = painted_surface(flat_motion_surface(vertex));
    return TemporalRaster(shade(surface, ambient_visibility(surface)), flat_hdr_motion(vertex));
}
