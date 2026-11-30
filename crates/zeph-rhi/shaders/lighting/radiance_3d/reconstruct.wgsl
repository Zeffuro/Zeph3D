struct Probe {
    radiance: vec4f,
    bounce: vec4f,
}

@group(0) @binding(0) var<storage, read> words: array<u32>;
@group(0) @binding(1) var<storage, read_write> scratch: array<Probe>;
@group(0) @binding(2) var<storage, read_write> resolved: array<Probe>;

const RECEIVER_COUNT: u32 = 0u;
const DIRECTION_COUNT: u32 = 1u;
const ENTRIES_PER_RECEIVER: u32 = 2u;
const SITE_DESCRIPTORS: u32 = 3u;
const BIN_RECORDS: u32 = 4u;
const RECEIVER_TAPS: u32 = 5u;
const ANGULAR_TAPS: u32 = 6u;
const DIRECTION_WEIGHTS: u32 = 7u;
const LEVEL_BASES: u32 = 8u;
const LEVEL_COUNTS: u32 = 12u;
const LEVELS: u32 = 4u;
const SPATIAL_TAP_COUNT: u32 = 8u;
const ANGULAR_TAP_COUNT: u32 = 4u;
const BIN_STRIDE: u32 = 9u;
const ABSENT: u32 = 0xffffffffu;
const RESOLVE_LANES: u32 = 128u;

fn load_float(index: u32) -> f32 {
    return bitcast<f32>(words[index]);
}

fn load_rgb(index: u32) -> vec3f {
    return vec3f(load_float(index), load_float(index + 1u), load_float(index + 2u));
}

fn find_bin(site: u32, angular_index: u32) -> u32 {
    let descriptor = words[SITE_DESCRIPTORS] + 2u * site;
    var lo = words[descriptor];
    var hi = lo + words[descriptor + 1u];
    while lo < hi {
        let mid = lo + (hi - lo) / 2u;
        let record = words[BIN_RECORDS] + BIN_STRIDE * mid;
        let candidate = words[record];
        if candidate == angular_index {
            return record;
        }
        if candidate < angular_index {
            lo = mid + 1u;
        } else {
            hi = mid;
        }
    }
    return ABSENT;
}

@compute @workgroup_size(64)
fn spatial(@builtin(global_invocation_id) id: vec3u) {
    let entries = words[ENTRIES_PER_RECEIVER];
    if id.x >= words[RECEIVER_COUNT] * entries {
        return;
    }
    let receiver = id.x / entries;
    let receiver_entry = id.x % entries;
    var level = 0u;
    while level + 1u < LEVELS {
        let level_end = words[LEVEL_BASES + level] + words[LEVEL_COUNTS + level];
        if receiver_entry < level_end {
            break;
        }
        level++;
    }
    let angular_index = receiver_entry - words[LEVEL_BASES + level];
    let first_tap = words[RECEIVER_TAPS] + 2u * SPATIAL_TAP_COUNT * (receiver * LEVELS + level);
    var radiance = vec4f(0.0);
    var bounce = vec4f(0.0);
    for (var tap = 0u; tap < SPATIAL_TAP_COUNT; tap++) {
        let offset = first_tap + 2u * tap;
        let site = words[offset];
        let weight = load_float(offset + 1u);
        if site == ABSENT || weight == 0.0 {
            continue;
        }
        let record = find_bin(site, angular_index);
        if record == ABSENT {
            continue;
        }
        let sample_weight = weight / f32(words[record + 1u]);
        radiance += vec4f(load_rgb(record + 2u), load_float(record + 8u)) * sample_weight;
        bounce += vec4f(load_rgb(record + 5u) * sample_weight, weight);
    }
    scratch[id.x] = Probe(radiance, bounce);
}

@compute @workgroup_size(RESOLVE_LANES)
fn resolve(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) lane: u32) {
    let receiver_base = group.x * words[ENTRIES_PER_RECEIVER];
    var total = vec4f(0.0);
    var total_bounce = vec4f(0.0);
    for (var direction = lane; direction < words[DIRECTION_COUNT]; direction += RESOLVE_LANES) {
        let cosine_weight = load_float(words[DIRECTION_WEIGHTS] + direction);
        var radiance = vec3f(0.0);
        var bounce = vec3f(0.0);
        var transmission = 1.0;
        for (var level = 0u; level < LEVELS; level++) {
            let first_tap = words[ANGULAR_TAPS] + 2u * ANGULAR_TAP_COUNT * (direction * LEVELS + level);
            let level_base = receiver_base + words[LEVEL_BASES + level];
            var interval = vec4f(0.0);
            var bounce_and_support = vec4f(0.0);
            for (var tap = 0u; tap < ANGULAR_TAP_COUNT; tap++) {
                let offset = first_tap + 2u * tap;
                let angular_weight = load_float(offset + 1u);
                if angular_weight == 0.0 {
                    continue;
                }
                let value = scratch[level_base + words[offset]];
                interval += angular_weight * value.radiance;
                bounce_and_support += angular_weight * value.bounce;
            }
            let support = bounce_and_support.w;
            if support == 0.0 {
                total.w += cosine_weight * transmission;
                break;
            }
            radiance += transmission * (interval.xyz / support);
            bounce += transmission * (bounce_and_support.xyz / support);
            transmission *= min(1.0, interval.w / support);
            if transmission == 0.0 {
                break;
            }
        }
        total += vec4f(cosine_weight * radiance, 0.0);
        total_bounce += vec4f(cosine_weight * bounce, 0.0);
    }
    // Finish sampling the receiver's spatial records before reusing the first 128 slots.
    storageBarrier();
    let slot = receiver_base + lane;
    scratch[slot] = Probe(total, total_bounce);
    storageBarrier();
    for (var stride = RESOLVE_LANES / 2u; stride > 0u; stride /= 2u) {
        if lane < stride {
            let left = scratch[slot];
            let right = scratch[slot + stride];
            scratch[slot] = Probe(left.radiance + right.radiance, left.bounce + right.bounce);
        }
        storageBarrier();
    }
    if lane == 0u {
        resolved[group.x] = scratch[receiver_base];
    }
}
