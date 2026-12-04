@group(0) @binding(0) var albedo_texture: texture_2d<f32>;
@group(0) @binding(1) var albedo_sampler: sampler;

struct RasterVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) outline: vec3f,
    @location(3) @interpolate(flat) bounds: vec4f,
};

@vertex
fn vs_main(
    @location(0) position: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) auxiliary: vec4f,
    @location(4) bounds: vec4f,
) -> RasterVertex {
    return RasterVertex(position, color, uv, auxiliary.xyw, bounds);
}

@fragment
fn fs_main(vertex: RasterVertex) -> @location(0) vec4<f32> {
    return sprite_opaque(vertex.color, vertex.uv, vertex.outline, vertex.bounds);
}

fn sprite_opaque(tint: vec4f, uv: vec2f, outline: vec3f, bounds: vec4f) -> vec4f {
    let dx = dpdx(uv);
    let dy = dpdy(uv);
    if outline.z == -2.0 {
        if !sprite_outline(albedo_texture, albedo_sampler, uv, bounds, outline.x, outline.y != 0.0, dx, dy) {
            discard;
        }
        return tint;
    }
    let color = tint * textureSampleGrad(albedo_texture, albedo_sampler, uv, dx, dy);
    if color.a < 0.5 {
        discard;
    }
    return vec4<f32>(color.rgb, 1.0);
}

@fragment
fn fs_blend(vertex: BlendVertex) -> @location(0) vec4<f32> {
    let dx = dpdx(vertex.uv);
    let dy = dpdy(vertex.uv);
    if vertex.radii.x > 0.0 {
        return vec4f(vertex.color.rgb, vertex.color.a * outline_coverage(albedo_texture, albedo_sampler, vertex));
    }
    return vertex.color * textureSampleGrad(albedo_texture, albedo_sampler, vertex.uv, dx, dy);
}
