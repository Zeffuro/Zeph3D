struct LocalLight {
    position_range: vec4<f32>,
    color_intensity: vec4<f32>,
    direction_inner_cos: vec4<f32>,
    cone: vec4<f32>,
};

struct FogUniform {
    view_depth: vec4<f32>,
    color_strength: vec4<f32>,
    distance: vec4<f32>,
};

struct GradeUniform {
    gain: vec4<f32>,
    contrast_saturation: vec4<f32>,
};

struct AoUniform {
    settings: vec4<f32>,
};

struct HeightFogUniform {
    color_density: vec4<f32>,
    profile: vec4<f32>,
};

struct ShadowCascadeUniform {
    far_matrix: mat4x4<f32>,
    depth: vec4<f32>,
    bias: vec4<f32>,
};

struct LightingUniforms {
    camera_matrix: mat4x4<f32>,
    light_matrix: mat4x4<f32>,
    eye: vec4<f32>,
    sun: vec4<f32>,
    settings: vec4<f32>,
    local_light_count: vec4<u32>,
    local_lights: array<LocalLight, 8>,
    fog: FogUniform,
    bloom: vec4<f32>,
    grade: GradeUniform,
    ao: AoUniform,
    view_depth: vec4<f32>,
    height_fog: HeightFogUniform,
    shadow_cascades: ShadowCascadeUniform,
    local_shadows: array<vec4f, 33>,
    sky_matrix: mat4x4f,
    environment_irradiance: array<vec4f, 9>,
    grade_ranges: array<vec4f, 3>,
};

@group(0) @binding(0) var<uniform> lighting: LightingUniforms;
@group(1) @binding(0) var hdr: texture_2d<f32>;
@group(1) @binding(1) var shadow: texture_depth_2d;
@group(2) @binding(0) var glow: texture_2d<f32>;

@vertex
fn vs_resolve(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

fn filmic(color: vec3<f32>) -> vec3<f32> {
    return clamp(
        (color * (2.51 * color + 0.03)) / (color * (2.43 * color + 0.59) + 0.14),
        vec3<f32>(0.0), vec3<f32>(1.0),
    );
}

fn apply_grade(color: vec3<f32>, grade: GradeUniform) -> vec3<f32> {
    let luma = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    let saturated = mix(vec3<f32>(luma), color, grade.contrast_saturation.y);
    let pivot = vec3<f32>(0.18);
    let contrasted = pivot + (saturated - pivot) * grade.contrast_saturation.x;
    var graded = contrasted * grade.gain.rgb;
    let ranges = lighting.grade_ranges;
    if ranges[2].w != 0.0 {
        let warmth = grade.contrast_saturation.z;
        let tint = grade.contrast_saturation.w;
        graded *= vec3f(1.0) + warmth * vec3f(0.25, 0.0, -0.25) + tint * vec3f(0.125, -0.125, 0.125);
        let brightness = sqrt(clamp(luma, 0.0, 1.0));
        let shadow = 1.0 - smoothstep(0.0, 0.5, brightness);
        let highlight = smoothstep(0.5, 1.0, brightness);
        graded *= vec3f(1.0) + shadow * ranges[0].rgb + (1.0 - shadow - highlight) * ranges[1].rgb + highlight * ranges[2].rgb;
        graded = (graded - ranges[0].w) / (1.0 - ranges[0].w - ranges[1].w);
    }
    return clamp(graded, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn encode_srgb(color: vec3<f32>) -> vec3<f32> {
    let low = color * 12.92;
    let high = 1.055 * pow(color, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, color <= vec3<f32>(0.0031308));
}

fn shadow_depth(pixel: vec2<f32>) -> f32 {
    let extent = vec2<f32>(textureDimensions(hdr));
    let ratio = select(1.0, 2.0, lighting.shadow_cascades.depth.w > 0.0);
    let side = min(extent.x / ratio, extent.y);
    let size = vec2<f32>(ratio * side, side);
    let uv = (pixel - 0.5 * (extent - size)) / size;
    if any(uv < vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) {
        return 0.014;
    }
    return textureLoad(shadow, vec2<i32>(uv * vec2<f32>(textureDimensions(shadow))), 0);
}

fn resolve_color(pixel: vec2<f32>, hdr_color: vec3<f32>) -> vec4<f32> {
    let mode = lighting.settings.z;
    var color = hdr_color;
    if mode == 1.0 {
        color = vec3<f32>(shadow_depth(pixel.xy));
    } else if mode != 2.0 && mode != 6.0 && mode != 9.0 && mode != 10.0 && mode != 11.0 && mode != 12.0 {
        color *= exp2(lighting.settings.x);
        if mode == 3.0 {
            color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
        } else {
            color = filmic(color);
        }
    }
    if mode == 0.0 && lighting.grade.gain.w == 1.0 {
        color = apply_grade(color, lighting.grade);
    }
    if lighting.settings.w == 1.0 {
        color = encode_srgb(color);
    }
    return vec4<f32>(color, 1.0);
}

@fragment
fn fs_resolve(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    if lighting.settings.z == 7.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    return resolve_color(pixel.xy, textureLoad(hdr, vec2<i32>(pixel.xy), 0).rgb);
}

@fragment
fn fs_bloom(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    let start = 4 * vec2<i32>(pixel.xy) - 2;
    let edge = vec2<i32>(textureDimensions(hdr)) - 1;
    var sum = vec3<f32>(0.0);
    for (var y = 0; y < 8; y++) {
        let weight_y = f32(min(y + 1, 8 - y));
        for (var x = 0; x < 8; x++) {
            let source = clamp(start + vec2<i32>(x, y), vec2<i32>(0), edge);
            let color = textureLoad(hdr, source, 0).rgb;
            let peak = max(color.r, max(color.g, color.b));
            let excess = max(peak - lighting.bloom.x, 0.0) / max(peak, 1e-5);
            let weight_x = f32(min(x + 1, 8 - x));
            sum += color * (excess * weight_x * weight_y);
        }
    }
    return vec4<f32>(sum * (1.0 / 400.0), 1.0);
}

fn bloom_color(pixel: vec2<f32>) -> vec3<f32> {
    let position = pixel * 0.25 - 0.5;
    let base = vec2<i32>(floor(position));
    let weight = fract(position);
    let edge = vec2<i32>(textureDimensions(glow)) - 1;
    let lo = clamp(base, vec2<i32>(0), edge);
    let hi = clamp(base + 1, vec2<i32>(0), edge);
    let top = mix(textureLoad(glow, lo, 0).rgb, textureLoad(glow, vec2<i32>(hi.x, lo.y), 0).rgb, weight.x);
    let bottom = mix(textureLoad(glow, vec2<i32>(lo.x, hi.y), 0).rgb, textureLoad(glow, hi, 0).rgb, weight.x);
    return lighting.bloom.y * mix(top, bottom, weight.y);
}

@fragment
fn fs_resolve_bloom(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    let bloom = bloom_color(pixel.xy);
    if lighting.settings.z == 7.0 {
        return resolve_color(pixel.xy, bloom);
    }
    return resolve_color(pixel.xy, textureLoad(hdr, vec2<i32>(pixel.xy), 0).rgb + bloom);
}
