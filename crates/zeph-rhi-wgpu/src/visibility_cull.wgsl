struct View {
    clip: mat4x4f,
    planes: array<vec4f, 6>,
}

struct Instance {
    center_half_size: vec4f,
    color: vec4f,
}

struct DrawIndexed {
    index_count: u32,
    instance_count: atomic<u32>,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
}

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<uniform> counts: vec4u;
@group(0) @binding(2) var<storage, read> instances: array<Instance>;
@group(0) @binding(3) var<storage, read_write> visible: array<u32>;
@group(0) @binding(4) var<storage, read_write> draw: DrawIndexed;
@group(0) @binding(5) var<storage, read_write> material_draws: array<DrawIndexed>;
@group(0) @binding(6) var<storage, read_write> visibility_blocks: array<u32>;

var<workgroup> low_mask: atomic<u32>;
var<workgroup> high_mask: atomic<u32>;

fn frustum_contains(bounds: vec4f) -> bool {
    for (var i = 0u; i < 6u; i++) {
        let p = view.planes[i];
        let distance = p.x * bounds.x + p.y * bounds.y + p.z * bounds.z + p.w;
        let reach = bounds.w * (abs(p.x) + abs(p.y) + abs(p.z));
        if !(distance + reach >= 0.0) {
            return false;
        }
    }
    return true;
}

@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) gid: vec3u) {
    let id = gid.x;
    if id >= counts.x || !frustum_contains(instances[id].center_half_size) {
        return;
    }
    let slot = atomicAdd(&draw.instance_count, 1u);
    visible[slot] = id;
}

@compute @workgroup_size(64)
fn mark_visible(
    @builtin(global_invocation_id) gid: vec3u,
    @builtin(local_invocation_index) lane: u32,
    @builtin(workgroup_id) block: vec3u,
) {
    if lane == 0u {
        atomicStore(&low_mask, 0u);
        atomicStore(&high_mask, 0u);
    }
    workgroupBarrier();
    if gid.x < counts.x && frustum_contains(instances[gid.x].center_half_size) {
        if lane < 32u {
            atomicOr(&low_mask, 1u << lane);
        } else {
            atomicOr(&high_mask, 1u << (lane - 32u));
        }
    }
    workgroupBarrier();
    if lane == 0u {
        visibility_blocks[block.x * 3u] = atomicLoad(&low_mask);
        visibility_blocks[block.x * 3u + 1u] = atomicLoad(&high_mask);
    }
}

fn block_count(block: u32) -> u32 {
    return countOneBits(visibility_blocks[block * 3u]) + countOneBits(visibility_blocks[block * 3u + 1u]);
}

@compute @workgroup_size(64)
fn scan_blocks(@builtin(local_invocation_index) lane: u32) {
    let blocks = (counts.x + 63u) / 64u;
    let range = (blocks + 63u) / 64u;
    let first = min(blocks, lane * range);
    let end = min(blocks, first + range);
    var total = 0u;
    for (var block = first; block < end; block++) {
        total += block_count(block);
    }
    // Keep each range total in its first offset word until every lane has read it.
    if first < end {
        visibility_blocks[first * 3u + 2u] = total;
    }
    storageBarrier();

    var offset = 0u;
    for (var before = 0u; before < lane && before * range < blocks; before++) {
        offset += visibility_blocks[before * range * 3u + 2u];
    }
    storageBarrier();
    for (var block = first; block < end; block++) {
        visibility_blocks[block * 3u + 2u] = offset;
        offset += block_count(block);
    }
    if lane == 63u {
        atomicStore(&draw.instance_count, offset);
    }
}

@compute @workgroup_size(64)
fn scatter_visible(
    @builtin(global_invocation_id) gid: vec3u,
    @builtin(local_invocation_index) lane: u32,
    @builtin(workgroup_id) block: vec3u,
) {
    if gid.x >= counts.x {
        return;
    }
    let start = block.x * 3u;
    let word = lane / 32u;
    let mask = visibility_blocks[start + word];
    let bit = 1u << (lane % 32u);
    if (mask & bit) == 0u {
        return;
    }
    let prior_word = select(0u, visibility_blocks[start], word == 1u);
    let rank = countOneBits(prior_word) + countOneBits(mask & (bit - 1u));
    visible[visibility_blocks[start + 2u] + rank] = gid.x;
}

@compute @workgroup_size(64)
fn finalize_material_draws(@builtin(global_invocation_id) gid: vec3u) {
    if gid.x < arrayLength(&material_draws) {
        atomicStore(&material_draws[gid.x].instance_count, atomicLoad(&draw.instance_count));
    }
}
