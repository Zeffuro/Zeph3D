const AUTHORED_LEAF = 0x80000000u;
const AUTHORED_MISS = 0xffffffffu;
const AUTHORED_NODE_WORDS = 8u;
const AUTHORED_TRIANGLE_WORDS = 20u;
const AUTHORED_MATERIAL_WORDS = 20u;

struct AuthoredRay {
    origin: vec3f,
    direction: vec3f,
    t_min: f32,
}

struct AuthoredIntersection {
    valid: bool,
    t: f32,
    u: f32,
    v: f32,
}

struct AuthoredHit {
    t: f32,
    u: f32,
    v: f32,
    id: u32,
    emission: vec3f,
}

fn authored_float(offset: u32) -> f32 {
    return bitcast<f32>(words[offset]);
}

fn authored_vec3(offset: u32) -> vec3f {
    return vec3f(authored_float(offset), authored_float(offset + 1u), authored_float(offset + 2u));
}

fn authored_intersects_box(ray: AuthoredRay, offset: u32, closest_t: f32) -> bool {
    let lo = authored_vec3(offset);
    let hi = authored_vec3(offset + 3u);
    var near = ray.t_min;
    var far = closest_t;
    for (var axis = 0u; axis < 3u; axis++) {
        let direction = ray.direction[axis];
        let origin = ray.origin[axis];
        if direction == 0.0 {
            if origin < lo[axis] || origin > hi[axis] {
                return false;
            }
        } else {
            let first = (lo[axis] - origin) / direction;
            let second = (hi[axis] - origin) / direction;
            near = max(near, min(first, second));
            far = min(far, max(first, second));
        }
    }
    // Allow rounding differences between the slab and triangle calculations at contact.
    let roundoff = max(abs(near), abs(far)) * 0.000001;
    return near <= far || near - far <= roundoff;
}

fn authored_intersect_triangle(ray: AuthoredRay, offset: u32, closest_t: f32) -> AuthoredIntersection {
    let a = authored_vec3(offset);
    let edge_ab = authored_vec3(offset + 3u) - a;
    let edge_ac = authored_vec3(offset + 6u) - a;
    let p = cross(ray.direction, edge_ac);
    let determinant = dot(edge_ab, p);
    let miss = AuthoredIntersection(false, 0.0, 0.0, 0.0);
    if !(determinant > 0.0 || (words[offset + 18u] == 1u && determinant < 0.0)) {
        return miss;
    }
    let from_a = ray.origin - a;
    let u = dot(from_a, p) / determinant;
    if !(u >= 0.0 && u <= 1.0) {
        return miss;
    }
    let q = cross(from_a, edge_ab);
    let v = dot(ray.direction, q) / determinant;
    if !(v >= 0.0 && u + v <= 1.0) {
        return miss;
    }
    let t = dot(edge_ac, q) / determinant;
    return AuthoredIntersection(t >= ray.t_min && t <= closest_t, t, u, v);
}

fn authored_uv(offset: u32, hit: AuthoredIntersection) -> vec2f {
    let a = vec2f(authored_float(offset), authored_float(offset + 1u));
    let b = vec2f(authored_float(offset + 2u), authored_float(offset + 3u));
    let c = vec2f(authored_float(offset + 4u), authored_float(offset + 5u));
    return a * (1.0 - (hit.u + hit.v)) + b * hit.u + c * hit.v;
}

fn authored_address(value: f32, mode: u32) -> f32 {
    switch mode {
        case 1u: { return fract(value); }
        case 2u: { return 1.0 - abs(1.0 - 2.0 * fract(0.5 * value)); }
        default: { return clamp(value, 0.0, 1.0); }
    }
}

fn authored_texel_index(value: i32, size: i32, mode: u32) -> u32 {
    if mode == 1u {
        return u32((value + size) % size);
    }
    return u32(clamp(value, 0, size - 1));
}

fn authored_texel(origin: u32, size: vec2i, point: vec2i, modes: vec2u, decode_rgb: bool) -> vec4f {
    let x = authored_texel_index(point.x, size.x, modes.x);
    let y = authored_texel_index(point.y, size.y, modes.y);
    let rgba = unpack4x8unorm(words[origin + y * u32(size.x) + x]);
    if !decode_rgb {
        return rgba;
    }
    let srgb = rgba.rgb;
    let linear = select(pow((srgb + 0.055) / 1.055, vec3f(2.4)), srgb / 12.92,
                        srgb <= vec3f(0.04045));
    return vec4f(linear, rgba.a);
}

fn authored_sample(base: u32, image_offset: u32, flags: u32, uv: vec2f, rgb: bool) -> vec4f {
    if image_offset == 0u {
        return vec4f(1.0);
    }
    let descriptor = base + image_offset;
    let size = vec2i(i32(words[descriptor]), i32(words[descriptor + 1u]));
    let origin = base + words[descriptor + 3u];
    let decode_rgb = rgb && words[descriptor + 2u] != 0u;
    let modes = vec2u(flags & 3u, (flags >> 2u) & 3u);
    let coord = vec2f(authored_address(uv.x, modes.x), authored_address(uv.y, modes.y)) * vec2f(size);
    if (flags & 16u) == 0u {
        return authored_texel(origin, size, vec2i(floor(coord)), modes, decode_rgb);
    }
    let center = coord - vec2f(0.5);
    let corner = vec2i(floor(center));
    let t = fract(center);
    let a = authored_texel(origin, size, corner, modes, decode_rgb);
    let b = authored_texel(origin, size, corner + vec2i(1, 0), modes, decode_rgb);
    let c = authored_texel(origin, size, corner + vec2i(0, 1), modes, decode_rgb);
    let d = authored_texel(origin, size, corner + vec2i(1, 1), modes, decode_rgb);
    return mix(mix(a, b, t.x), mix(c, d, t.x), t.y);
}

fn authored_covered(base: u32, material: u32, hit: AuthoredIntersection) -> bool {
    let cutoff = authored_float(material + 17u);
    if cutoff < 0.0 {
        return true;
    }
    let alpha = dot(authored_vec3(material + 14u), vec3f(1.0 - (hit.u + hit.v), hit.u, hit.v));
    let uv = authored_uv(material + 2u, hit);
    return alpha * authored_sample(base, words[material], words[material + 18u], uv, false).a >= cutoff;
}

fn authored_hit(origin: vec3f, direction: vec3f, t_min: f32, t_max: f32) -> AuthoredHit {
    let ray = AuthoredRay(origin, direction, t_min);
    let base = authored_base();
    let node_base = base + words[base + 3u];
    let triangle_base = base + words[base + 4u];
    let material_offset = words[base + 6u];
    let node_count = words[base];
    var nearest = vec3f(t_max, 0.0, 0.0);
    var nearest_id = AUTHORED_MISS;
    var nearest_offset = 0u;
    var nearest_material = 0u;
    var node_index = 0u;
    while node_index < node_count {
        let node = node_base + node_index * AUTHORED_NODE_WORDS;
        let first = words[node + 6u];
        let second = words[node + 7u];
        let leaf = (first & AUTHORED_LEAF) != 0u;
        if !authored_intersects_box(ray, node, nearest.x) {
            node_index = select(second, node_index + 1u, leaf);
            continue;
        }
        if !leaf {
            node_index = first;
            continue;
        }

        let start = first & ~AUTHORED_LEAF;
        for (var index_in_leaf = 0u; index_in_leaf < second; index_in_leaf++) {
            let slot = start + index_in_leaf;
            let triangle = triangle_base + slot * AUTHORED_TRIANGLE_WORDS;
            let hit = authored_intersect_triangle(ray, triangle, nearest.x);
            if hit.valid {
                let id = words[triangle + 19u];
                if hit.t < nearest.x || (hit.t == nearest.x && id < nearest_id) {
                    let material = base + material_offset + slot * AUTHORED_MATERIAL_WORDS;
                    if material_offset != 0u && !authored_covered(base, material, hit) {
                        continue;
                    }
                    nearest = vec3f(hit.t, hit.u, hit.v);
                    nearest_id = id;
                    nearest_offset = triangle;
                    nearest_material = material;
                }
            }
        }
        node_index++;
    }

    var emission = vec3f(0.0);
    if nearest_id != AUTHORED_MISS {
        emission = authored_vec3(nearest_offset + 9u) * (1.0 - (nearest.y + nearest.z))
            + authored_vec3(nearest_offset + 12u) * nearest.y
            + authored_vec3(nearest_offset + 15u) * nearest.z;
        if material_offset != 0u && words[nearest_material + 1u] != 0u {
            let hit = AuthoredIntersection(true, nearest.x, nearest.y, nearest.z);
            let uv = authored_uv(nearest_material + 8u, hit);
            emission *= authored_sample(base, words[nearest_material + 1u],
                                        words[nearest_material + 19u], uv, true).rgb;
        }
    }
    return AuthoredHit(nearest.x, nearest.y, nearest.z, nearest_id, emission);
}
