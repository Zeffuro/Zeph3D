
struct RadianceSprite {
    grid: vec4u,
    canvas_uv: vec4f,
    ambient: vec4f,
}

@group(1) @binding(0) var<uniform> radiance_sprite: RadianceSprite;
@group(1) @binding(1) var<storage, read> radiance_image: array<vec4f>;

fn radiance_pixel(pixel: vec2u) -> vec3f {
    return radiance_image[pixel.y * radiance_sprite.grid.x + pixel.x].rgb;
}

fn radiance_at(position: vec2f) -> vec3f {
    let grid = radiance_sprite.grid.xy;
    let uv = position * radiance_sprite.canvas_uv.xy + radiance_sprite.canvas_uv.zw;
    let pixel = clamp(uv * vec2f(grid) - 0.5, vec2f(0.0), vec2f(grid - 1u));
    let lo = vec2u(pixel);
    let hi = min(lo + 1u, grid - 1u);
    let weight = fract(pixel);
    let top = mix(radiance_pixel(lo), radiance_pixel(vec2u(hi.x, lo.y)), weight.x);
    let bottom = mix(radiance_pixel(vec2u(lo.x, hi.y)), radiance_pixel(hi), weight.x);
    return radiance_sprite.ambient.rgb + mix(top, bottom, weight.y);
}

@fragment
fn fs_radiance_2d(vertex: RasterVertex) -> @location(0) vec4f {
    let color = vertex.color * textureSample(albedo_texture, albedo_sampler, vertex.uv);
    if color.a < 0.5 {
        discard;
    }
    return vec4f(color.rgb * radiance_at(vertex.position.xy), 1.0);
}
