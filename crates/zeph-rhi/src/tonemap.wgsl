struct LightingUniforms {
    camera_matrix: mat4x4<f32>,
    light_matrix: mat4x4<f32>,
    eye: vec4<f32>,
    sun: vec4<f32>,
    settings: vec4<f32>,
};

@group(0) @binding(0) var<uniform> lighting: LightingUniforms;
@group(1) @binding(0) var hdr: texture_2d<f32>;
@group(1) @binding(1) var shadow: texture_depth_2d;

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

fn encode_srgb(color: vec3<f32>) -> vec3<f32> {
    let low = color * 12.92;
    let high = 1.055 * pow(color, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, color <= vec3<f32>(0.0031308));
}

fn shadow_depth(pixel: vec2<f32>) -> f32 {
    let extent = vec2<f32>(textureDimensions(hdr));
    let side = min(extent.x, extent.y);
    let uv = (pixel - 0.5 * (extent - vec2<f32>(side))) / side;
    if any(uv < vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) {
        return 0.014;
    }
    return textureLoad(shadow, vec2<i32>(uv * vec2<f32>(textureDimensions(shadow))), 0);
}

@fragment
fn fs_resolve(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    let mode = lighting.settings.z;
    var color = textureLoad(hdr, vec2<i32>(pixel.xy), 0).rgb;
    if mode == 1.0 {
        color = vec3<f32>(shadow_depth(pixel.xy));
    } else if mode != 2.0 {
        color *= exp2(lighting.settings.x);
        if mode == 3.0 {
            color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
        } else {
            color = filmic(color);
        }
    }
    if lighting.settings.w == 1.0 {
        color = encode_srgb(color);
    }
    return vec4<f32>(color, 1.0);
}
