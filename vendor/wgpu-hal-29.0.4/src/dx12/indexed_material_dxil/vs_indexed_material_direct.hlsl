struct NagaConstants {
    int first_vertex;
    int first_instance;
    uint other;
};
ConstantBuffer<NagaConstants> _NagaConstants: register(b1);

struct VisibilityMaterialInput {
    float3 position : LOC0;
    float4 color : LOC1;
    float2 uv : LOC2;
    float4 normal_roughness : LOC3;
    float4 tangent : LOC4;
    float4 emissive_occlusion : LOC5;
    float4 surface : LOC6;
    float4 metal_normal_uv : LOC7;
    float4 occlusion_emissive_uv : LOC8;
};

struct VisibilityMaterialOutput {
    float4 position : SV_Position;
    float4 color : LOC0;
    float4 normal_roughness : LOC1;
    float4 view_metallic : LOC2;
    float2 uv : LOC3;
    float4 tangent : LOC4;
    nointerpolation float4 emissive_occlusion : LOC5;
    nointerpolation float3 surface : LOC6;
    float4 metal_normal_uv : LOC7;
    float4 occlusion_emissive_uv : LOC8;
};

struct IndexedMaterialView {
    row_major float4x4 clip_;
    float4 planes[6];
    float4 eye;
};

struct IndexedMaterialInstance {
    float4 center_half_size;
    float4 color;
};

cbuffer indexed_view : register(b0) { IndexedMaterialView indexed_view; }

struct VertexOutput_vs_indexed_material_direct {
    float4 color_1 : LOC0;
    float4 normal_roughness : LOC1;
    float4 view_metallic : LOC2;
    float2 uv : LOC3;
    float4 tangent : LOC4;
    nointerpolation float4 emissive_occlusion : LOC5;
    nointerpolation float3 surface : LOC6;
    float4 metal_normal_uv : LOC7;
    float4 occlusion_emissive_uv : LOC8;
    float4 position : SV_Position;
};

VisibilityMaterialOutput ConstructVisibilityMaterialOutput(float4 arg0, float4 arg1, float4 arg2, float4 arg3, float2 arg4, float4 arg5, float4 arg6, float3 arg7, float4 arg8, float4 arg9) {
    VisibilityMaterialOutput ret = (VisibilityMaterialOutput)0;
    ret.position = arg0;
    ret.color = arg1;
    ret.normal_roughness = arg2;
    ret.view_metallic = arg3;
    ret.uv = arg4;
    ret.tangent = arg5;
    ret.emissive_occlusion = arg6;
    ret.surface = arg7;
    ret.metal_normal_uv = arg8;
    ret.occlusion_emissive_uv = arg9;
    return ret;
}

VisibilityMaterialOutput indexed_material_vertex(VisibilityMaterialInput input_1, float3 world, float4 tint, float4x4 clip_, float4 eye)
{
    const VisibilityMaterialOutput visibilitymaterialoutput = ConstructVisibilityMaterialOutput(mul(float4(world, 1.0), clip_), (input_1.color * tint), input_1.normal_roughness, float4((eye.xyz - (world * eye.w)), input_1.surface.x), input_1.uv, input_1.tangent, input_1.emissive_occlusion, input_1.surface.yzw, input_1.metal_normal_uv, input_1.occlusion_emissive_uv);
    return visibilitymaterialoutput;
}

VisibilityMaterialOutput material_instance_vertex(VisibilityMaterialInput input_2, IndexedMaterialInstance instance)
{
    float3 world_1 = (instance.center_half_size.xyz + (input_2.position * instance.center_half_size.w));
    float4x4 _e12 = indexed_view.clip_;
    float4 _e15 = indexed_view.eye;
    const VisibilityMaterialOutput _e16 = indexed_material_vertex(input_2, world_1, instance.color, _e12, _e15);
    const VisibilityMaterialOutput visibilitymaterialoutput_1 = _e16;
    return visibilitymaterialoutput_1;
}

IndexedMaterialInstance ConstructIndexedMaterialInstance(float4 arg0, float4 arg1) {
    IndexedMaterialInstance ret = (IndexedMaterialInstance)0;
    ret.center_half_size = arg0;
    ret.color = arg1;
    return ret;
}

VertexOutput_vs_indexed_material_direct vs_indexed_material_direct(VisibilityMaterialInput input, float4 center_half_size : LOC9, float4 color : LOC10)
{
    const VisibilityMaterialOutput _e4 = material_instance_vertex(input, ConstructIndexedMaterialInstance(center_half_size, color));
    const VisibilityMaterialOutput visibilitymaterialoutput_2 = _e4;
    const VertexOutput_vs_indexed_material_direct visibilitymaterialoutput_2_ = { visibilitymaterialoutput_2.color, visibilitymaterialoutput_2.normal_roughness, visibilitymaterialoutput_2.view_metallic, visibilitymaterialoutput_2.uv, visibilitymaterialoutput_2.tangent, visibilitymaterialoutput_2.emissive_occlusion, visibilitymaterialoutput_2.surface, visibilitymaterialoutput_2.metal_normal_uv, visibilitymaterialoutput_2.occlusion_emissive_uv, visibilitymaterialoutput_2.position };
    return visibilitymaterialoutput_2_;
}
