@group(0) @binding(0) var<storage, read> words: array<u32>;
@group(0) @binding(1) var<storage, read_write> rays: array<vec4u>;
@group(0) @binding(2) var<storage, read_write> tallies: array<atomic<u32>>;

const DONOR_COUNT: u32 = 0u;
const RAYS_PER_DONOR: u32 = 1u;
const SITE_COUNT: u32 = 2u;
const DENSE_BIN_COUNT: u32 = 3u;
const DONORS: u32 = 6u;
const SITES: u32 = 9u;
const ANGULAR_WIDTHS: u32 = 10u;
const ANGULAR_HEIGHTS: u32 = 14u;
const DISTANCES: u32 = 18u;
const AUTHORED_GEOMETRY_OFFSET: u32 = 22u;
const AUTHORED_EMISSION_SCALE_WORD: u32 = 23u;

const LEVELS: u32 = 4u;
const DONOR_STRIDE: u32 = 12u;
const SITE_STRIDE: u32 = 2u;
const TALLY_STRIDE: u32 = 5u;
const BIN_STRIDE: u32 = 9u;
const EPSILON: f32 = 1e-8;
const TAU: f32 = 6.283185307179586;

fn load_float(index: u32) -> f32 {
    return bitcast<f32>(words[index]);
}

fn load_vec3(index: u32) -> vec3f {
    return vec3f(load_float(index), load_float(index + 1u), load_float(index + 2u));
}

fn radical_inverse_three(index: u32) -> f32 {
    var remaining = index;
    var value = 0.0;
    var scale = 1.0 / 3.0;
    while remaining != 0u {
        value += f32(remaining % 3u) * scale;
        remaining /= 3u;
        scale /= 3.0;
    }
    return value;
}

fn hemisphere_direction(normal: vec3f, azimuth: f32, cosine: f32) -> vec3f {
    let reference = select(vec3f(0.0, 1.0, 0.0), vec3f(1.0, 0.0, 0.0), abs(normal.x) < 0.9);
    let tangent = normalize(cross(reference, normal));
    let bitangent = cross(normal, tangent);
    let radius = sqrt(1.0 - cosine * cosine);
    let angle = TAU * azimuth;
    return tangent * (cos(angle) * radius) + bitangent * (sin(angle) * radius) + normal * cosine;
}

@compute @workgroup_size(64)
fn clear_tallies(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= words[DENSE_BIN_COUNT] {
        return;
    }
    let start = id.x * TALLY_STRIDE;
    for (var channel = 0u; channel < TALLY_STRIDE; channel++) {
        atomicStore(&tallies[start + channel], 0u);
    }
}

fn authored_base() -> u32 {
    return words[AUTHORED_GEOMETRY_OFFSET];
}

@compute @workgroup_size(64)
fn trace_authored_rays(@builtin(global_invocation_id) id: vec3u) {
    let rays_per_donor = words[RAYS_PER_DONOR];
    if id.x >= words[DONOR_COUNT] * rays_per_donor {
        return;
    }
    let donor = words[DONORS] + DONOR_STRIDE * (id.x / rays_per_donor);
    let sample_index = id.x % rays_per_donor + 1u;
    let halton_two = f32(reverseBits(sample_index)) * (1.0 / 4294967296.0);
    let azimuth = fract(halton_two + load_float(donor + 6u));
    let cosine = fract(radical_inverse_three(sample_index) + load_float(donor + 7u));
    let origin = load_vec3(donor);
    let direction = hemisphere_direction(load_vec3(donor + 3u), azimuth, cosine);
    let hit = authored_hit(origin, direction, EPSILON, load_float(DISTANCES + LEVELS - 1u));
    let scale = f32(words[AUTHORED_EMISSION_SCALE_WORD]);
    let fixed = vec3u(round(max(hit.emission, vec3f(0.0)) * scale));
    let ray_index = 2u * id.x;
    rays[ray_index] = vec4u(bitcast<u32>(azimuth), bitcast<u32>(cosine), bitcast<u32>(hit.t), hit.id);
    rays[ray_index + 1u] = vec4u(fixed, 0u);
}

@compute @workgroup_size(64)
fn deposit_authored_intervals(@builtin(global_invocation_id) id: vec3u) {
    let rays_per_donor = words[RAYS_PER_DONOR];
    if id.x >= words[DONOR_COUNT] * rays_per_donor {
        return;
    }
    let donor = words[DONORS] + DONOR_STRIDE * (id.x / rays_per_donor);
    let ray_index = 2u * id.x;
    let ray = rays[ray_index];
    let azimuth = bitcast<f32>(ray.x);
    let cosine = bitcast<f32>(ray.y);
    let distance = bitcast<f32>(ray.z);
    for (var level = 0u; level < LEVELS; level++) {
        let site_id = words[donor + 8u + level];
        let site = words[SITES] + SITE_STRIDE * site_id;
        let width = words[ANGULAR_WIDTHS + level];
        let height = words[ANGULAR_HEIGHTS + level];
        let column = min(u32(azimuth * f32(width)), width - 1u);
        let row = min(u32(cosine * f32(height)), height - 1u);
        let tally = TALLY_STRIDE * (words[site] + row * width + column);
        atomicAdd(&tallies[tally], 1u);
        if ray.w != AUTHORED_MISS && distance < load_float(DISTANCES + level) {
            let fixed = rays[ray_index + 1u];
            atomicAdd(&tallies[tally + 2u], fixed.x);
            atomicAdd(&tallies[tally + 3u], fixed.y);
            atomicAdd(&tallies[tally + 4u], fixed.z);
            break;
        }
        atomicAdd(&tallies[tally + 1u], 1u);
    }
}
