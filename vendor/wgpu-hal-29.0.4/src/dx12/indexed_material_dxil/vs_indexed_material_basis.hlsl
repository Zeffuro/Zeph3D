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

struct IndexedBasisInput {
    float4 x : LOC11;
    float4 y : LOC12;
    float4 z : LOC13;
};

struct IndexedBasisSurface {
    float3 position;
    int _pad1_0;
    float3 normal;
    int _pad2_0;
    float3 tangent;
    int _end_pad_0;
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

cbuffer indexed_view : register(b0) { IndexedMaterialView indexed_view; }

struct VertexOutput_vs_indexed_material_basis {
    float4 color_1 : LOC0;
    float4 normal_roughness : LOC1;
    float4 view_metallic : LOC2;
    float2 uv : LOC3;
    float4 tangent_2 : LOC4;
    nointerpolation float4 emissive_occlusion : LOC5;
    nointerpolation float3 surface : LOC6;
    float4 metal_normal_uv : LOC7;
    float4 occlusion_emissive_uv : LOC8;
    float4 position_2 : SV_Position;
};

float3 indexed_basis_unit(float3 value)
{
    float m = max(abs(value.x), max(abs(value.y), abs(value.z)));
    if ((m == 0.0)) {
        return value;
    }
    return normalize((value / (m).xxx));
}

IndexedBasisSurface ConstructIndexedBasisSurface(float3 arg0, float3 arg1, float3 arg2) {
    IndexedBasisSurface ret = (IndexedBasisSurface)0;
    ret.position = arg0;
    ret.normal = arg1;
    ret.tangent = arg2;
    return ret;
}

IndexedBasisSurface indexed_basis_surface_vectors(float3 position_1, float3 normal_1, float3 tangent_1, IndexedBasisInput basis_1)
{
    float3 x = basis_1.x.xyz;
    float3 y = basis_1.y.xyz;
    float3 z = basis_1.z.xyz;
    float divisor = basis_1.y.w;
    float3 a = (x / (divisor).xxx);
    float3 b = (y / (divisor).xxx);
    float3 c = (z / (divisor).xxx);
    float3x3 normal_basis = float3x3(cross(b, c), cross(c, a), cross(a, b));
    const float3 _e25 = indexed_basis_unit(mul(normal_1, normal_basis));
    const float3 _e28 = indexed_basis_unit(mul(tangent_1, float3x3(a, b, c)));
    const IndexedBasisSurface indexedbasissurface = ConstructIndexedBasisSurface(mul(position_1, float3x3(x, y, z)), _e25, _e28);
    return indexedbasissurface;
}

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

VertexOutput_vs_indexed_material_basis vs_indexed_material_basis(VisibilityMaterialInput input, float4 center_half_size : LOC9, float4 color : LOC10, IndexedBasisInput basis)
{
    float3 position = (float3)0;
    float3 normal = (float3)0;
    float3 tangent = (float3)0;
    VisibilityMaterialOutput output = (VisibilityMaterialOutput)0;

    position = (input.position * center_half_size.w);
    normal = input.normal_roughness.xyz;
    tangent = input.tangent.xyz;
    if ((basis.x.w != 0.0)) {
        float3 _e19 = normal;
        float3 _e20 = tangent;
        const IndexedBasisSurface _e21 = indexed_basis_surface_vectors(input.position, _e19, _e20, basis);
        position = _e21.position;
        normal = _e21.normal;
        tangent = _e21.tangent;
    }
    float3 _e26 = position;
    float3 world_1 = (center_half_size.xyz + _e26);
    float4x4 _e30 = indexed_view.clip_;
    float4 _e33 = indexed_view.eye;
    const VisibilityMaterialOutput _e34 = indexed_material_vertex(input, world_1, color, _e30, _e33);
    output = _e34;
    float3 _e37 = normal;
    output.normal_roughness = float4(_e37, input.normal_roughness.w);
    float3 _e42 = tangent;
    output.tangent = float4(_e42, input.tangent.w);
    VisibilityMaterialOutput _e46 = output;
    const VisibilityMaterialOutput visibilitymaterialoutput_1 = _e46;
    const VertexOutput_vs_indexed_material_basis visibilitymaterialoutput_1_ = { visibilitymaterialoutput_1.color, visibilitymaterialoutput_1.normal_roughness, visibilitymaterialoutput_1.view_metallic, visibilitymaterialoutput_1.uv, visibilitymaterialoutput_1.tangent, visibilitymaterialoutput_1.emissive_occlusion, visibilitymaterialoutput_1.surface, visibilitymaterialoutput_1.metal_normal_uv, visibilitymaterialoutput_1.occlusion_emissive_uv, visibilitymaterialoutput_1.position };
    return visibilitymaterialoutput_1_;
}
