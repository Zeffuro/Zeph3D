struct Glyphs {
    cell: vec4<u32>,
    background: vec4<u32>,
    rows: array<vec4<u32>, 18>,
};

@group(0) @binding(0) var cells: texture_2d<f32>;
@group(0) @binding(1) var<uniform> glyphs: Glyphs;
@group(0) @binding(2) var camera_depth: texture_depth_2d;
@group(0) @binding(3) var camera_depth_msaa: texture_depth_multisampled_2d;

@vertex
fn vs_glyphs(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> {
    let coord = vec2<f32>(f32((vertex << 1u) & 2u), f32(vertex & 2u));
    return vec4<f32>(coord * 2.0 - 1.0, 0.0, 1.0);
}

fn encode_srgb(color: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(color, vec3<f32>(1.0 / 2.4)) - 0.055,
                  12.92 * color, color <= vec3<f32>(0.0031308));
}

fn output_color(bytes: vec3<u32>, srgb_target: bool) -> vec4<f32> {
    let srgb = vec3<f32>(bytes) / 255.0;
    if srgb_target {
        let linear = select(pow((srgb + 0.055) / 1.055, vec3<f32>(2.4)),
                            srgb / 12.92, srgb <= vec3<f32>(0.04045));
        return vec4<f32>(linear, 1.0);
    }
    return vec4<f32>(srgb, 1.0);
}

fn depth_glyph(depth: f32) -> u32 {
    if depth <= 0.0 {
        return 0u;
    }
    // A soft knee keeps the reverse-Z values of ordinary perspective scenes legible.
    return max(1u, u32(round(9.0 * depth / (depth + 0.02))));
}

fn cell_coord(position: vec4<f32>) -> vec2<i32> {
    return vec2<i32>(vec2<u32>(position.xy) / glyphs.cell.xy);
}

fn nearest_depth(position: vec4<f32>) -> f32 {
    let coord = cell_coord(position);
    return max(max(textureLoad(camera_depth_msaa, coord, 0), textureLoad(camera_depth_msaa, coord, 1)),
               max(textureLoad(camera_depth_msaa, coord, 2), textureLoad(camera_depth_msaa, coord, 3)));
}

fn glyph_color(position: vec4<f32>, encoded_input: bool, srgb_target: bool, depth: f32) -> vec4<f32> {
    let pixel = vec2<u32>(position.xy);
    let offset = pixel % glyphs.cell.xy;
    if offset.x < 1u || offset.x > 5u || offset.y < 1u || offset.y > 7u {
        return output_color(glyphs.background.rgb, srgb_target);
    }
    let coord = pixel / glyphs.cell.xy;
    var color = clamp(textureLoad(cells, vec2<i32>(coord), 0).rgb,
                      vec3<f32>(0.0), vec3<f32>(1.0));
    if !encoded_input {
        color = encode_srgb(color);
    }
    let bytes = vec3<u32>(round(color * 255.0));
    let luma = (54u * bytes.r + 183u * bytes.g + 19u * bytes.b) / 256u;
    let glyph = select(((max(luma, 40u) - 40u) * 9u + 107u) / 215u, depth_glyph(depth), depth >= 0.0);
    let row = glyph * 7u + offset.y - 1u;
    let mask = glyphs.rows[row / 4u][row % 4u];
    if (mask & (1u << (5u - offset.x))) == 0u {
        return output_color(glyphs.background.rgb, srgb_target);
    }
    return output_color(bytes + (vec3<u32>(255u) - bytes) / 5u, srgb_target);
}

fn contour_color(coord: vec2<i32>, encoded_input: bool) -> vec3<f32> {
    let raw = clamp(textureLoad(cells, coord, 0).rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(encode_srgb(raw), raw, encoded_input);
}

fn max_channel(color: vec3<f32>) -> f32 {
    return max(max(color.r, color.g), color.b);
}

fn contour_glyph(position: vec4<f32>, encoded_input: bool, srgb_target: bool) -> vec4<f32> {
    let pixel = vec2<u32>(position.xy);
    let coord = vec2<i32>(pixel / glyphs.cell.xy);
    let color = contour_color(coord, encoded_input);
    let bytes = vec3<u32>(round(color * 255.0));
    let background = vec3<u32>(7u, 9u, 13u) + bytes / 6u;
    let offset = pixel % glyphs.cell.xy;
    if any(offset < vec2<u32>(2u)) || any(offset > vec2<u32>(8u)) {
        return output_color(background, srgb_target);
    }

    // Forward differences mark only one cell along a hard boundary.
    let end = vec2<i32>(textureDimensions(cells)) - vec2<i32>(1);
    let right = contour_color(min(coord + vec2<i32>(1, 0), end), encoded_input);
    let below = contour_color(min(coord + vec2<i32>(0, 1), end), encoded_input);
    let dx = right - color;
    let dy = below - color;
    let across = max_channel(abs(dx));
    let down = max_channel(abs(dy));
    let x = offset.x - 2u;
    let y = offset.y - 2u;
    var ink = bytes;
    var covered: bool;
    if max(across, down) >= 0.24 {
        let neighbor = select(below, right, across >= down);
        ink = select(bytes, vec3<u32>(round(neighbor * 255.0)),
                     max_channel(neighbor) > max_channel(color));
        if across > down * 1.5 {
            covered = x == 3u;
        } else if down > across * 1.5 {
            covered = y == 3u;
        } else {
            covered = select(x == y, x + y == 6u, dot(dx, dy) >= 0.0);
        }
    } else {
        let luma = max((54u * bytes.r + 183u * bytes.g + 19u * bytes.b) / 256u,
                       max(max(bytes.r, bytes.g), bytes.b) / 5u);
        let glyph = ((max(luma, 24u) - 24u) * 9u + 115u) / 231u;
        let row = glyph * 7u + y;
        let mask = glyphs.rows[row / 4u][row % 4u];
        let column = (x * 5u + 2u) / 7u;
        covered = (mask & (1u << (4u - column))) != 0u;
    }
    return output_color(select(background, ink + (vec3<u32>(255u) - ink) / 6u, covered),
                        srgb_target);
}

@fragment
fn fs_glyphs_srgb(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return glyph_color(position, false, true, -1.0);
}

@fragment
fn fs_glyphs_unorm(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return glyph_color(position, false, false, -1.0);
}

@fragment
fn fs_glyphs_encoded(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return glyph_color(position, true, false, -1.0);
}

@fragment
fn fs_contour_srgb(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return contour_glyph(position, false, true);
}

@fragment
fn fs_contour_unorm(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return contour_glyph(position, false, false);
}

@fragment
fn fs_contour_encoded(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return contour_glyph(position, true, false);
}

@fragment
fn fs_depth_srgb(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return glyph_color(position, false, true, textureLoad(camera_depth, cell_coord(position), 0));
}

@fragment
fn fs_depth_unorm(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return glyph_color(position, false, false, textureLoad(camera_depth, cell_coord(position), 0));
}

@fragment
fn fs_depth_encoded(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return glyph_color(position, true, false, textureLoad(camera_depth, cell_coord(position), 0));
}

@fragment
fn fs_depth_msaa_srgb(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return glyph_color(position, false, true, nearest_depth(position));
}

@fragment
fn fs_depth_msaa_unorm(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return glyph_color(position, false, false, nearest_depth(position));
}

@fragment
fn fs_depth_msaa_encoded(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return glyph_color(position, true, false, nearest_depth(position));
}
