struct LightingPrefix {
    camera_matrix: mat4x4<f32>,
    light_matrix: mat4x4<f32>,
    eye: vec4<f32>,
    sun: vec4<f32>,
    settings: vec4<f32>,
};

@group(0) @binding(0) var<uniform> lighting: LightingPrefix;
@group(1) @binding(0) var glyphs: texture_2d<f32>;
@group(1) @binding(1) var glyph_sampler: sampler;

struct OverlayVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs_main(
    @location(0) clip: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
) -> OverlayVertex {
    return OverlayVertex(clip, color, uv);
}

fn output_color(color: vec3<f32>) -> vec4<f32> {
    if lighting.settings.w == 1.0 {
        let low = color * 12.92;
        let high = 1.055 * pow(color, vec3<f32>(1.0 / 2.4)) - 0.055;
        return vec4<f32>(select(high, low, color <= vec3<f32>(0.0031308)), 1.0);
    }
    return vec4<f32>(color, 1.0);
}

@fragment
fn fs_solid(vertex: OverlayVertex) -> @location(0) vec4<f32> {
    return output_color(vertex.color.rgb);
}

@fragment
fn fs_glyph(vertex: OverlayVertex) -> @location(0) vec4<f32> {
    let color = vertex.color * textureSample(glyphs, glyph_sampler, vertex.uv);
    if color.a < 0.5 {
        discard;
    }
    return output_color(color.rgb);
}

@fragment
fn fs_image_blend(vertex: BlendVertex) -> @location(0) vec4<f32> {
    let dx = dpdx(vertex.uv);
    let dy = dpdy(vertex.uv);
    if vertex.radii.x > 0.0 {
        return vec4f(output_color(vertex.color.rgb).rgb, vertex.color.a * outline_coverage(glyphs, glyph_sampler, vertex));
    }
    let color = vertex.color * textureSampleGrad(glyphs, glyph_sampler, vertex.uv, dx, dy);
    return vec4<f32>(output_color(color.rgb).rgb, color.a);
}
