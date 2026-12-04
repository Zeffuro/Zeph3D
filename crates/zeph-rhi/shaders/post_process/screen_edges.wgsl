struct LocalLight {
    position_range: vec4f,
    color_intensity: vec4f,
    direction_inner_cos: vec4f,
    cone: vec4f,
};

struct FogUniform {
    view_depth: vec4f,
    color_strength: vec4f,
    distance: vec4f,
};

struct GradeUniform {
    gain: vec4f,
    contrast_saturation: vec4f,
};

struct AoUniform {
    settings: vec4f,
};

struct HeightFogUniform {
    color_density: vec4f,
    profile: vec4f,
};

struct ShadowCascadeUniform {
    far_matrix: mat4x4f,
    depth: vec4f,
    bias: vec4f,
};

struct ScreenEdgeUniform {
    color_opacity: vec4f,
    shape: vec4f,
};

struct LightingUniforms {
    camera_matrix: mat4x4f,
    light_matrix: mat4x4f,
    eye: vec4f,
    sun: vec4f,
    settings: vec4f,
    local_light_count: vec4u,
    local_lights: array<LocalLight, 8>,
    fog: FogUniform,
    bloom: vec4f,
    grade: GradeUniform,
    ao: AoUniform,
    view_depth: vec4f,
    height_fog: HeightFogUniform,
    shadow_cascades: ShadowCascadeUniform,
    local_shadows: array<vec4f, 33>,
    sky_matrix: mat4x4f,
    environment_irradiance: array<vec4f, 9>,
    grade_ranges: array<vec4f, 3>,
    screen_edges: ScreenEdgeUniform,
};

@group(0) @binding(0) var<uniform> lighting: LightingUniforms;
@group(1) @binding(0) var surface_position: texture_2d<f32>;

@vertex
fn vs_screen_edges(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4f(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

fn depth_jump(before: f32, after: f32) -> f32 {
    // Subtract the slope opposite the farther sample so a tilted plane stays clear.
    return max(before, after) - max(0.0, -min(before, after));
}

fn crease_angle(a: vec3f, b: vec3f) -> f32 {
    let lengths = dot(a, a) * dot(b, b);
    if lengths <= 1e-24 {
        return 0.0;
    }
    return 1.0 - clamp(dot(a, b) * inverseSqrt(lengths), -1.0, 1.0);
}

@fragment
fn fs_screen_edges(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let pixel = vec2i(position.xy);
    let center = textureLoad(surface_position, pixel, 0);
    if center.w == 0.0 {
        discard;
    }
    let edge = vec2i(textureDimensions(surface_position)) - 1;
    let width = i32(round(lighting.screen_edges.shape.x));
    let x = vec2i(width, 0);
    let y = vec2i(0, width);
    let left = textureLoad(surface_position, max(pixel - x, vec2i(0)), 0);
    let right = textureLoad(surface_position, min(pixel + x, edge), 0);
    let up = textureLoad(surface_position, max(pixel - y, vec2i(0)), 0);
    let down = textureLoad(surface_position, min(pixel + y, edge), 0);
    let style = lighting.screen_edges.color_opacity;
    if min(min(left.w, right.w), min(up.w, down.w)) == 0.0 {
        return vec4f(style.rgb * style.a, style.a);
    }

    let dx0 = left.xyz - center.xyz;
    let dx1 = right.xyz - center.xyz;
    let dy0 = up.xyz - center.xyz;
    let dy1 = down.xyz - center.xyz;
    let view = lighting.view_depth;
    let center_depth = abs(dot(view, vec4f(center.xyz, 1.0)));
    let depth_threshold = max(0.02, center_depth * lighting.screen_edges.shape.y);
    let depths = vec4f(dot(view.xyz, dx0), dot(view.xyz, dx1), dot(view.xyz, dy0), dot(view.xyz, dy1));
    let jump = max(depth_jump(depths.x, depths.y), depth_jump(depths.z, depths.w));
    var coverage = smoothstep(depth_threshold, depth_threshold * 1.5, jump);
    let angle = lighting.screen_edges.shape.z;
    if angle > 0.0 && coverage < 1.0 {
        let toward_camera = max(depth_jump(-depths.x, -depths.y), depth_jump(-depths.z, -depths.w));
        if toward_camera < depth_threshold {
            let crease = max(
                crease_angle(cross(dx0, dy0), cross(dx1, dy1)),
                crease_angle(cross(dx0, -dy1), cross(dx1, -dy0)),
            );
            let threshold = 1.0 - cos(radians(angle));
            coverage = max(coverage, smoothstep(threshold, threshold * 1.25, crease));
        }
    }
    if !(coverage > 0.0) {
        discard;
    }
    let alpha = coverage * style.a;
    return vec4f(style.rgb * alpha, alpha);
}
