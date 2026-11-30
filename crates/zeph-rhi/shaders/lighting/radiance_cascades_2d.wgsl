struct Params {
    image: vec4u,
    level: vec4u,
    parent: vec4u,
    world_range: vec4f,
}

struct Block {
    bounds: vec4f,
    radiance: vec4f,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> blocks: array<Block>;
@group(0) @binding(2) var<storage, read> parent_intervals: array<vec4f>;
@group(0) @binding(3) var<storage, read_write> output_intervals: array<vec4f>;

const TAU: f32 = 6.283185307179586;

fn cell_center(index: u32, count: u32, stride: u32) -> f32 {
    let start = index * stride;
    let stop = min(start + stride, count);
    return 0.5 * (f32(start) + f32(stop));
}

struct AxisNeighbors {
    lo: u32,
    hi: u32,
    fraction: f32,
}

fn neighbors(point: f32, count: u32, grid_count: u32, stride: u32) -> AxisNeighbors {
    let last = grid_count - 1u;
    let lower = floor(point / f32(stride) - 0.5);
    let lo = min(u32(max(0.0, lower)), last);
    let hi = min(lo + 1u, last);
    if lo == hi {
        return AxisNeighbors(lo, hi, 0.0);
    }
    // The final cell can be shorter than the nominal stride.
    let start = cell_center(lo, count, stride);
    let stop = cell_center(hi, count, stride);
    let fraction = clamp((point - start) / (stop - start), 0.0, 1.0);
    return AxisNeighbors(lo, hi, fraction);
}

fn child_pair(probe: vec2u, angle: u32) -> vec4f {
    let offset = (probe.y * params.parent.x + probe.x) * params.parent.z + 2u * angle;
    return 0.5 * (parent_intervals[offset] + parent_intervals[offset + 1u]);
}

fn gather_parent(point: vec2f, angle: u32) -> vec4f {
    let x = neighbors(point.x, params.image.x, params.parent.x, params.parent.w);
    let y = neighbors(point.y, params.image.y, params.parent.y, params.parent.w);
    let top = mix(child_pair(vec2u(x.lo, y.lo), angle),
                  child_pair(vec2u(x.hi, y.lo), angle), x.fraction);
    let bottom = mix(child_pair(vec2u(x.lo, y.hi), angle),
                     child_pair(vec2u(x.hi, y.hi), angle), x.fraction);
    return mix(top, bottom, y.fraction);
}

fn clip_axis(span: vec2f, origin: f32, direction: f32, lo: f32, hi: f32) -> vec2f {
    if direction == 0.0 {
        if origin < lo || origin > hi {
            return vec2f(1.0, 0.0);
        }
        return span;
    }
    let inv = 1.0 / direction;
    let a = (lo - origin) * inv;
    let b = (hi - origin) * inv;
    return vec2f(max(span.x, min(a, b)), min(span.y, max(a, b)));
}

fn trace_interval(origin: vec2f, direction: vec2f) -> vec4f {
    let span = params.world_range.zw;
    var nearest = span.y;
    var value = vec4f(0.0, 0.0, 0.0, 1.0);
    for (var index = 0u; index < params.image.z; index++) {
        let block = blocks[index];
        let x = clip_axis(span, origin.x, direction.x, block.bounds.x, block.bounds.z);
        if x.x >= nearest || x.y < x.x {
            continue;
        }
        let hit = clip_axis(x, origin.y, direction.y, block.bounds.y, block.bounds.w);
        if hit.x <= hit.y && hit.x < nearest {
            nearest = hit.x;
            value = vec4f(block.radiance.xyz, 0.0);
        }
    }
    return value;
}

@compute @workgroup_size(64)
fn cascade(@builtin(global_invocation_id) id: vec3u) {
    let index = id.x;
    let directions = params.level.z;
    if index >= params.level.x * params.level.y * directions {
        return;
    }
    let probe = index / directions;
    let angle = index % directions;
    let point = vec2f(
        cell_center(probe % params.level.x, params.image.x, params.level.w),
        cell_center(probe / params.level.x, params.image.y, params.level.w),
    );
    let theta = TAU * (f32(angle) + 0.5) / f32(directions);
    let direction = vec2f(cos(theta), sin(theta)) * vec2f(params.image.xy) / params.world_range.xy;
    var value = trace_interval(point, direction);
    if params.parent.x != 0u && value.w > 0.0 {
        let far_radiance = gather_parent(point, angle);
        value = vec4f(value.xyz + value.w * far_radiance.xyz, value.w * far_radiance.w);
    }
    output_intervals[index] = value;
}

@compute @workgroup_size(64)
fn resolve(@builtin(global_invocation_id) id: vec3u) {
    let index = id.x;
    if index >= params.image.x * params.image.y {
        return;
    }
    let directions = params.level.z;
    let start = index * directions;
    var sum = vec3f(0.0);
    for (var angle = 0u; angle < directions; angle++) {
        sum += parent_intervals[start + angle].xyz;
    }
    output_intervals[index] = vec4f(sum / f32(directions), 0.0);
}
