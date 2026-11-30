@group(0) @binding(5) var<storage, read_write> reconstruction_input: array<u32>;

const RESIDENT_SITE_DESCRIPTORS: u32 = 3u;
const RESIDENT_BIN_RECORDS: u32 = 4u;
const PACK_LANES: u32 = 64u;
const PACK_OFFSETS_PER_WORD: u32 = 4u;
const PACK_WORDS_PER_SITE: u32 = PACK_LANES / PACK_OFFSETS_PER_WORD;

fn count_occupied_bins(dense_base: u32, first: u32, stop: u32) -> u32 {
    var occupied = 0u;
    for (var bin = first; bin < stop; bin++) {
        if atomicLoad(&tallies[TALLY_STRIDE * (dense_base + bin)]) != 0u {
            occupied++;
        }
    }
    return occupied;
}

fn bins_per_pack_lane(capacity: u32) -> u32 {
    return (capacity + PACK_LANES - 1u) / PACK_LANES;
}

fn write_resident_bin(packed: u32, bin: u32, tally: u32, samples: u32) {
    let radiance = vec3f(
        f32(atomicLoad(&tallies[tally + 2u])),
        f32(atomicLoad(&tallies[tally + 3u])),
        f32(atomicLoad(&tallies[tally + 4u])),
    ) * (1.0 / f32(words[AUTHORED_EMISSION_SCALE_WORD]));
    let transparent = f32(atomicLoad(&tallies[tally + 1u]));
    reconstruction_input[packed] = bin;
    reconstruction_input[packed + 1u] = samples;
    reconstruction_input[packed + 2u] = bitcast<u32>(radiance.x);
    reconstruction_input[packed + 3u] = bitcast<u32>(radiance.y);
    reconstruction_input[packed + 4u] = bitcast<u32>(radiance.z);
    reconstruction_input[packed + 5u] = 0u;
    reconstruction_input[packed + 6u] = 0u;
    reconstruction_input[packed + 7u] = 0u;
    reconstruction_input[packed + 8u] = bitcast<u32>(transparent);
}

fn pack_resident_range(dense_base: u32, first: u32, stop: u32, packed_base: u32) {
    var packed = packed_base;
    for (var bin = first; bin < stop; bin++) {
        let tally = TALLY_STRIDE * (dense_base + bin);
        let samples = atomicLoad(&tallies[tally]);
        if samples == 0u {
            continue;
        }
        write_resident_bin(packed, bin, tally, samples);
        packed += BIN_STRIDE;
    }
}

@compute @workgroup_size(PACK_LANES)
fn count_resident_sites(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= words[SITE_COUNT] {
        return;
    }
    let index = SITE_STRIDE * id.x;
    let site = words[SITES] + index;
    let dense_base = words[site];
    let capacity = words[site + 1u];
    let bins_per_lane = bins_per_pack_lane(capacity);
    // Deposit has finished reading Rays. Its allocation covers 4 sites * 16 vectors
    // per receiver, with at least 64 rays * 2 vectors allocated per receiver.
    let offset_base = id.x * PACK_WORDS_PER_SITE;
    var occupied = 0u;
    var first = 0u;
    for (var word = 0u; first < capacity; word++) {
        var offsets = vec4u(0u);
        for (var component = 0u; component < PACK_OFFSETS_PER_WORD && first < capacity; component++) {
            offsets[component] = occupied;
            let stop = min(first + bins_per_lane, capacity);
            occupied += count_occupied_bins(dense_base, first, stop);
            first = stop;
        }
        rays[offset_base + word] = offsets;
    }
    let descriptor = reconstruction_input[RESIDENT_SITE_DESCRIPTORS] + index;
    reconstruction_input[descriptor + 1u] = occupied;
}

@compute @workgroup_size(1)
fn prefix_resident_sites() {
    let descriptor_base = reconstruction_input[RESIDENT_SITE_DESCRIPTORS];
    var prefix = 0u;
    for (var site = 0u; site < words[SITE_COUNT]; site++) {
        let descriptor = descriptor_base + SITE_STRIDE * site;
        reconstruction_input[descriptor] = prefix;
        prefix += reconstruction_input[descriptor + 1u];
    }
}

@compute @workgroup_size(PACK_LANES)
fn pack_resident_serial(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= words[SITE_COUNT] {
        return;
    }
    let index = SITE_STRIDE * id.x;
    let site = words[SITES] + index;
    let descriptor = reconstruction_input[RESIDENT_SITE_DESCRIPTORS] + index;
    let packed_base = reconstruction_input[RESIDENT_BIN_RECORDS] + BIN_STRIDE * reconstruction_input[descriptor];
    pack_resident_range(words[site], 0u, words[site + 1u], packed_base);
}

@compute @workgroup_size(PACK_LANES)
fn pack_resident_parallel(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) lane: u32) {
    let index = SITE_STRIDE * group.x;
    let site = words[SITES] + index;
    let dense_base = words[site];
    let capacity = words[site + 1u];
    let bins_per_lane = bins_per_pack_lane(capacity);
    let first = lane * bins_per_lane;
    if first >= capacity {
        return;
    }
    let stop = min(first + bins_per_lane, capacity);
    let offsets = rays[group.x * PACK_WORDS_PER_SITE + lane / PACK_OFFSETS_PER_WORD];
    let lane_offset = offsets[lane % PACK_OFFSETS_PER_WORD];
    let descriptor = reconstruction_input[RESIDENT_SITE_DESCRIPTORS] + index;
    let packed_base = reconstruction_input[RESIDENT_BIN_RECORDS]
        + BIN_STRIDE * (reconstruction_input[descriptor] + lane_offset);
    pack_resident_range(dense_base, first, stop, packed_base);
}
