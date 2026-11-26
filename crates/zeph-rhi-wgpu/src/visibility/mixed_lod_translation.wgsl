struct LodTranslation {
    displacement: vec3f,
    count: u32,
}

@group(0) @binding(9) var<uniform> lod_translation: LodTranslation;
@group(0) @binding(10) var<storage, read> lod_base: array<Instance>;
@group(0) @binding(11) var<storage, read> lod_negative_words: array<u32>;
@group(0) @binding(12) var<storage, read_write> lod_candidates: array<Instance>;

@compute @workgroup_size(64)
fn translate_and_cull_mixed_lods(@builtin(global_invocation_id) gid: vec3u) {
    let id = gid.x;
    if id >= mixed_lod.params.x || id >= lod_translation.count {
        return;
    }
    let instance = lod_base[id];
    var bounds = instance.center_half_size;
    if any(lod_translation.displacement != vec3f(0.0)) {
        let negative = (lod_negative_words[id / 32u] & (1u << (id % 32u))) != 0u;
        let offset = select(lod_translation.displacement, -lod_translation.displacement, negative);
        bounds = vec4f(bounds.xyz + offset, bounds.w);
    }
    lod_candidates[id] = Instance(bounds, instance.color);
    classify_mixed_lod(id, bounds);
}
