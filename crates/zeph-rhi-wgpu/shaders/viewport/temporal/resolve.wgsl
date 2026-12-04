@group(0) @binding(0) var raster_color: texture_2d<f32>;
@group(0) @binding(1) var motion_vectors: texture_2d<f32>;
@group(0) @binding(2) var previous_color: texture_2d<f32>;
@group(0) @binding(3) var<uniform> settings: TemporalSettings;
@group(0) @binding(4) var resolved_color: texture_2d<f32>;

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4f(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_resolve(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let texel = vec2i(position.xy);
    let fresh = vec4f(textureLoad(raster_color, texel, 0).rgb, 1.0);
    if settings.history_enabled == 0u {
        return fresh;
    }

    let motion = textureLoad(motion_vectors, texel, 0);
    if !valid_history_motion(motion) {
        return fresh;
    }
    return accumulate_history(texel, motion, fresh);
}

fn valid_history_motion(motion: vec4f) -> bool {
    return !(motion.a < 0.0 || (settings.stationary == 0u && motion.a < 1.0));
}

fn accumulate_history(texel: vec2i, motion: vec4f, fresh: vec4f) -> vec4f {
    let stationary = settings.stationary != 0u;
    let last_texel = texel - vec2i(motion.xy);
    let history = textureLoad(previous_color, last_texel, 0);
    let edge = vec2i(textureDimensions(raster_color)) - 1;
    var low = fresh.rgb;
    var high = fresh.rgb;
    for (var y = -1; y <= 1; y += 1) {
        for (var x = -1; x <= 1; x += 1) {
            let neighbor = clamp(texel + vec2i(x, y), vec2i(0), edge);
            if !stationary {
                let tap = textureLoad(motion_vectors, neighbor, 0);
                // Excluding other depths and motion keeps a moving silhouette from dragging old color.
                if tap.a < 1.0 || abs(tap.b - motion.b) > 0.002 || any(tap.xy != motion.xy) {
                    continue;
                }
            }
            let color = textureLoad(raster_color, neighbor, 0).rgb;
            low = min(low, color);
            high = max(high, color);
        }
    }

    let weight = min(history.a, f32(settings.sample_limit - 1u));
    let previous = clamp(history.rgb, low, high);
    return vec4f(mix(previous, fresh.rgb, 1.0 / (weight + 1.0)), weight + 1.0);
}

@fragment
fn fs_present(@builtin(position) position: vec4f) -> @location(0) vec4f {
    return vec4f(textureLoad(resolved_color, vec2i(position.xy), 0).rgb, 1.0);
}
