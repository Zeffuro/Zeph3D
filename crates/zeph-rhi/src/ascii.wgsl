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
