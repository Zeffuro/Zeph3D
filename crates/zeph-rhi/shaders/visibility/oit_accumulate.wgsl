struct IndexedOitOutput {
    @location(0) weighted_color: vec4f,
    @location(1) optical_depth: f32,
}

fn accumulate_oit(premultiplied: vec4f, reverse_depth: f32) -> IndexedOitOutput {
    let weight = mix(0.0625, 1.0, reverse_depth * reverse_depth);
    let transmittance = 1.0 - premultiplied.a;
    // Log transmittances add, so both attachments can use the same blend state.
    let optical_depth = -log2(max(transmittance, 1.0 / 65536.0));
    return IndexedOitOutput(premultiplied * weight, optical_depth);
}
