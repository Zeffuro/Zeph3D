enable wgpu_ray_query;

struct Light {
    position_range: vec4f,
    color_intensity: vec4f,
    direction_inner_cos: vec4f,
    cone: vec4f,
}

struct RayFrame {
    inverse: mat4x4f,
    eye: vec4f,
    extent_count: vec4u,
    lights: array<Light, 8>,
}

@group(0) @binding(0) var<uniform> view: RayFrame;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var occluders: acceleration_structure;
@group(0) @binding(3) var<storage, read_write> masks: array<u32>;
@group(0) @binding(4) var resolved: texture_storage_2d<r32uint, write>;

fn point(pixel: vec2i, z: f32) -> vec3f {
    let ndc = (vec2f(pixel) + 0.5) / vec2f(view.extent_count.xy)
        * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
    let world = view.inverse * vec4f(ndc, z, 1.0);
    return world.xyz / world.w;
}

fn depth_at(pixel: vec2i) -> f32 { return textureLoad(depth, pixel, 0); }

fn tangent(p: vec2i, axis: vec2i, center: vec3f) -> vec3f {
    let low = max(p - axis, vec2i(0));
    let high = min(p + axis, vec2i(view.extent_count.xy) - 1);
    let low_z = depth_at(low);
    let high_z = depth_at(high);
    let a = center - point(low, max(low_z, 0.0000001));
    let b = point(high, max(high_z, 0.0000001)) - center;
    return select(b, a, low_z > 0.0 && any(low != p)
        && (high_z == 0.0 || all(high == p) || dot(a, a) < dot(b, b)));
}

fn receiver_normal(p: vec2i, surface: vec3f) -> vec3f {
    let dx = tangent(p, vec2i(1, 0), surface);
    let dy = tangent(p, vec2i(0, 1), surface);
    let axis = cross(dx, dy);
    let len = dot(axis, axis);
    let to_eye = normalize(select(view.eye.xyz - surface, view.eye.xyz, view.eye.w == 1.0));
    let n = select(to_eye, axis * inverseSqrt(max(len, 0.000000000001)), len > 0.000000000001);
    return select(-n, n, dot(n, to_eye) >= 0.0);
}

fn in_light(light: Light, surface: vec3f, normal: vec3f) -> bool {
    if light.cone.y != 1.0 || light.cone.z <= 0.0 { return false; }
    let delta = light.position_range.xyz - surface;
    let d2 = dot(delta, delta);
    return d2 > 0.0001 && d2 < light.position_range.w * light.position_range.w
        && dot(normal, delta) > 0.0
        && dot(-delta * inverseSqrt(d2), light.direction_inner_cos.xyz) > light.cone.x;
}

fn blocked(origin: vec3f, emitter: vec3f) -> bool {
    let delta = emitter - origin;
    let distance = length(delta);
    if distance <= 0.002 { return false; }
    var query: ray_query;
    rayQueryInitialize(&query, occluders,
        RayDesc(RAY_FLAG_FORCE_NO_OPAQUE, 0xffu, 0.001, distance - 0.001, origin, delta / distance));
    return rayQueryProceed(&query);
}

fn half_extent() -> vec2u { return (view.extent_count.xy + 1u) / 2u; }

fn source_pixel(p: vec2u) -> vec2i {
    return vec2i(min(p * 2u + 1u, view.extent_count.xy - 1u));
}

@compute @workgroup_size(8, 8)
fn trace(@builtin(global_invocation_id) id: vec3u) {
    let grid = half_extent();
    if any(id.xy >= grid) { return; }
    let p = source_pixel(id.xy);
    let z = depth_at(p);
    var mask = 0u;
    if z > 0.0 {
        let surface = point(p, z);
        let normal = receiver_normal(p, surface);
        let origin = surface + 0.006 * normal;
        for (var i = 0u; i < view.extent_count.z; i++) {
            let light = view.lights[i];
            if in_light(light, surface, normal) {
                mask |= 1u << (8u + i);
                mask |= u32(blocked(origin, light.position_range.xyz)) << i;
            }
        }
    }
    masks[id.y * grid.x + id.x] = mask;
}

struct MaskChoice {
    mask: u32,
    disagreement: u32,
}

fn choose_mask(p: vec2u, z: f32) -> MaskChoice {
    let grid = half_extent();
    let g = p / 2u;
    let tap = masks[g.y * grid.x + g.x];
    if all(vec2i(p) == source_pixel(g)) { return MaskChoice(tap, 0u); }
    let offset = vec2i(select(-1, 1, (p.x & 1u) != 0u), select(-1, 1, (p.y & 1u) != 0u));
    var best_delta = 0.05;
    var nearest = 0u;
    var any_tap = 0u;
    var all_taps = 0xffffu;
    for (var i = 0u; i < 4u; i++) {
        let step = vec2i(i32(i & 1u), i32(i >> 1u)) * offset;
        let q = vec2u(clamp(vec2i(g) + step, vec2i(0), vec2i(grid) - 1));
        let delta = abs(depth_at(source_pixel(q)) - z) / z;
        if delta < 0.05 {
            let bits = masks[q.y * grid.x + q.x];
            any_tap |= bits;
            all_taps &= bits;
            if delta < best_delta {
                best_delta = delta;
                nearest = bits;
            }
        }
    }
    return MaskChoice(nearest, any_tap ^ all_taps);
}

@compute @workgroup_size(8, 8)
fn resolve(@builtin(global_invocation_id) id: vec3u) {
    if any(id.xy >= view.extent_count.xy) { return; }
    let p = vec2i(id.xy);
    let z = depth_at(p);
    var occlusion = 0u;
    if z > 0.0 {
        let choice = choose_mask(id.xy, z);
        let tested = (choice.mask >> 8u) & 0xffu;
        let uncertain = (choice.disagreement | (choice.disagreement >> 8u) | ~tested) & 0xffu;
        occlusion = choice.mask & 0xffu;
        if uncertain != 0u && any(p != source_pixel(id.xy / 2u)) {
            let surface = point(p, z);
            let normal = receiver_normal(p, surface);
            let origin = surface + 0.006 * normal;
            for (var i = 0u; i < view.extent_count.z; i++) {
                let bit = 1u << i;
                if (uncertain & bit) == 0u { continue; }
                occlusion &= ~bit;
                let light = view.lights[i];
                if in_light(light, surface, normal) {
                    occlusion |= u32(blocked(origin, light.position_range.xyz)) << i;
                }
            }
        }
    }
    textureStore(resolved, p, vec4u((bitcast<u32>(z) & 0xffffff00u) | occlusion, 0u, 0u, 0u));
}
