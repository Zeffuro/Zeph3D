struct GuideVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(@location(0) clip: vec4<f32>, @location(1) color: vec4<f32>) -> GuideVertex {
    return GuideVertex(clip, color);
}

@fragment
fn fs_main(vertex: GuideVertex) -> @location(0) vec4<f32> {
    return vec4<f32>(vertex.color.rgb, 1.0);
}
