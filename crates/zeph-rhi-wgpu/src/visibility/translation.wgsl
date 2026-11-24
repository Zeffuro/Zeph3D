struct Instance {
    center_half_size: vec4f,
    color: vec4f,
}

struct Translation {
    displacement: vec3f,
    count: u32,
}

@group(0) @binding(0) var<storage, read> base: array<Instance>;
@group(0) @binding(1) var<storage, read> negative_words: array<u32>;
@group(0) @binding(2) var<uniform> translation: Translation;
@group(0) @binding(3) var<storage, read_write> candidates: array<Instance>;

@compute @workgroup_size(64)
fn translate_candidates(@builtin(global_invocation_id) invocation: vec3u) {
    let slot = invocation.x;
    if slot >= translation.count {
        return;
    }
    var instance = base[slot];
    if any(translation.displacement != vec3f(0.0)) {
        let negative = (negative_words[slot / 32u] & (1u << (slot % 32u))) != 0u;
        let offset = select(translation.displacement, -translation.displacement, negative);
        instance.center_half_size = vec4f(instance.center_half_size.xyz + offset, instance.center_half_size.w);
    }
    candidates[slot] = instance;
}
