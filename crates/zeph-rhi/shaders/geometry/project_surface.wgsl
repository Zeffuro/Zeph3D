struct Surface {
    color: vec4f,
    uv: vec2f,
    normal: vec3f,
    light: f32,
};

struct ZephVertex {
    @builtin(position) position: vec4f,
    @location(0) color: vec4f,
    @location(1) uv: vec2f,
    @location(2) normal: vec3f,
};

@group(0) @binding(0) var zeph_base_texture: texture_2d<f32>;
@group(0) @binding(1) var zeph_base_sampler: sampler;

@vertex
fn zeph_vs(
    @location(0) position: vec4f,
    @location(1) color: vec4f,
    @location(2) uv: vec2f,
    @location(3) normal: vec4f,
) -> ZephVertex {
    return ZephVertex(position, color, uv, normal.xyz);
}

fn zeph_shade(color: vec4f, vertex: ZephVertex) -> vec4f {
    let normal = select(vec3f(0.0, 0.0, 1.0), normalize(vertex.normal), dot(vertex.normal, vertex.normal) > 0.00001);
    let light = max(0.0, dot(normal, normalize(vec3f(-0.45, 0.75, 0.6))));
    let input = Surface(color, vertex.uv, normal, light);
    return vec4f(surface(input, zeph_params()), 1.0);
}

@fragment
fn zeph_fs_mesh(vertex: ZephVertex) -> @location(0) vec4f {
    return zeph_shade(vertex.color, vertex);
}

@fragment
fn zeph_fs_textured_mesh(vertex: ZephVertex) -> @location(0) vec4f {
    let color = vertex.color * textureSample(zeph_base_texture, zeph_base_sampler, vertex.uv);
    return zeph_shade(color, vertex);
}

@fragment
fn zeph_fs_sampled(vertex: ZephVertex) -> @location(0) vec4f {
    let color = vertex.color * textureSample(zeph_base_texture, zeph_base_sampler, vertex.uv);
    if color.a < 0.5 {
        discard;
    }
    return zeph_shade(color, vertex);
}
