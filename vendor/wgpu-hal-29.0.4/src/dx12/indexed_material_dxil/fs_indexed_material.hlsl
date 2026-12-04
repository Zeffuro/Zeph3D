struct NagaConstants {
    int first_vertex;
    int first_instance;
    uint other;
};
ConstantBuffer<NagaConstants> _NagaConstants: register(b1);

struct DetailVertex {
    float4 position : SV_Position;
    float4 color : LOC0;
    float4 normal_roughness : LOC1;
    float4 view_metallic : LOC2;
    float2 uv : LOC3;
    float4 tangent : LOC4;
    nointerpolation float4 emissive_occlusion : LOC5;
    nointerpolation float normal_scale : LOC6;
    nointerpolation float alpha_cutoff : LOC7;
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

Texture2D<float4> base_color_map : register(t0);
SamplerState nagaSamplerHeap[2048]: register(s0, space0);
SamplerComparisonState nagaComparisonSamplerHeap[2048]: register(s2048, space0);
StructuredBuffer<uint> nagaGroup0SamplerIndexArray : register(t1, space0);
static const SamplerState base_color_sampler = nagaSamplerHeap[nagaGroup0SamplerIndexArray[0]];
Texture2D<float4> metallic_roughness_map : register(t2);
StructuredBuffer<uint> nagaGroup1SamplerIndexArray : register(t3, space0);
static const SamplerState metallic_roughness_sampler = nagaSamplerHeap[nagaGroup1SamplerIndexArray[0]];
Texture2D<float4> normal_map : register(t4);
StructuredBuffer<uint> nagaGroup2SamplerIndexArray : register(t7, space0);
static const SamplerState normal_sampler = nagaSamplerHeap[nagaGroup2SamplerIndexArray[0]];
Texture2D<float4> occlusion_map : register(t5);
Texture2D<float4> emissive_map : register(t6);
static const SamplerState occlusion_sampler = nagaSamplerHeap[nagaGroup2SamplerIndexArray[1]];
static const SamplerState emissive_sampler = nagaSamplerHeap[nagaGroup2SamplerIndexArray[2]];

struct FragmentInput_fs_indexed_material {
    float4 color : LOC0;
    float4 normal_roughness : LOC1;
    float4 view_metallic : LOC2;
    float2 uv : LOC3;
    float4 tangent_1 : LOC4;
    nointerpolation float4 emissive_occlusion : LOC5;
    nointerpolation float3 surface : LOC6;
    float4 metal_normal_uv_1 : LOC7;
    float4 occlusion_emissive_uv_1 : LOC8;
    float4 position : SV_Position;
    bool front_2 : SV_IsFrontFace;
};

float3 unit(float3 v)
{
    return (v * rsqrt(max(dot(v, v), 1e-10)));
}

float smith(float n_dot_direction, float k)
{
    return (n_dot_direction / ((n_dot_direction * (1.0 - k)) + k));
}

float3 shade(float3 albedo, float3 normal, float3 view, float metallic, float roughness, float ambient)
{
    float3 light = float3(-0.41797766, 0.61701465, 0.6667739);
    const float3 _e11 = unit((view + light));
    float n_dot_l = max(dot(normal, light), 0.0);
    float n_dot_v = max(dot(normal, view), 0.0);
    float n_dot_h = max(dot(normal, _e11), 0.0);
    float v_dot_h = clamp(dot(view, _e11), 0.0, 1.0);
    float alpha = (roughness * roughness);
    float alpha2_ = (alpha * alpha);
    float denominator = (((n_dot_h * n_dot_h) * (alpha2_ - 1.0)) + 1.0);
    float distribution = (alpha2_ / ((3.1415927 * denominator) * denominator));
    float k_1 = (((roughness + 1.0) * (roughness + 1.0)) * 0.125);
    const float _e44 = smith(n_dot_l, k_1);
    const float _e45 = smith(n_dot_v, k_1);
    float visibility = (_e44 * _e45);
    float3 f0_ = lerp((0.04).xxx, albedo, metallic);
    float schlick = (1.0 - v_dot_h);
    float schlick2_ = (schlick * schlick);
    float3 fresnel = (f0_ + (((1.0).xxx - f0_) * ((schlick2_ * schlick2_) * schlick)));
    float3 specular = (fresnel * ((distribution * visibility) / max(((4.0 * n_dot_v) * n_dot_l), 0.0001)));
    float3 diffuse = (((((1.0).xxx - fresnel) * (1.0 - metallic)) * albedo) / (3.1415927).xxx);
    return ((ambient * albedo) + ((diffuse + specular) * (n_dot_l * 2.8)));
}

float3 mapped_normal(float3 geometric, float4 tangent, float3 encoded, float scale)
{
    bool local_1 = (bool)0;

    if (!((abs(tangent.w) < 0.5))) {
        local_1 = (scale == 0.0);
    } else {
        local_1 = true;
    }
    bool _e14 = local_1;
    if (_e14) {
        return geometric;
    }
    float3 orthogonal = (tangent.xyz - (geometric * dot(geometric, tangent.xyz)));
    if ((dot(orthogonal, orthogonal) < 1e-10)) {
        return geometric;
    }
    const float3 _e23 = unit(orthogonal);
    float3 bitangent = (cross(geometric, _e23) * sign(tangent.w));
    float3 sample_ = ((encoded * 2.0) - (1.0).xxx);
    float divisor = max(1.0, abs(scale));
    float3 mapped = (((_e23 * (sample_.x * (scale / divisor))) + (bitangent * (sample_.y * (scale / divisor)))) + (geometric * (sample_.z / divisor)));
    if ((dot(mapped, mapped) < 1e-10)) {
        return geometric;
    }
    const float3 _e52 = unit(mapped);
    return _e52;
}

float4 detail_surface(DetailVertex vertex_1, float4 metal_normal_uv, float4 occlusion_emissive_uv)
{
    float4 _e7 = base_color_map.Sample(base_color_sampler, vertex_1.uv);
    float4 base = (vertex_1.color * _e7);
    float4 _e12 = metallic_roughness_map.Sample(metallic_roughness_sampler, metal_normal_uv.xy);
    float2 packed = _e12.yz;
    float4 _e17 = normal_map.Sample(normal_sampler, metal_normal_uv.zw);
    float3 encoded_1 = _e17.xyz;
    float4 _e22 = occlusion_map.Sample(occlusion_sampler, occlusion_emissive_uv.xy);
    float occlusion = _e22.x;
    float4 _e27 = emissive_map.Sample(emissive_sampler, occlusion_emissive_uv.zw);
    float3 emission = (_e27.xyz * vertex_1.emissive_occlusion.xyz);
    float ambient_1 = (0.13 * lerp(1.0, occlusion, vertex_1.emissive_occlusion.w));
    const float3 _e40 = unit(vertex_1.normal_roughness.xyz);
    const float3 _e43 = mapped_normal(_e40, vertex_1.tangent, encoded_1, vertex_1.normal_scale);
    float roughness_1 = clamp(((vertex_1.normal_roughness.w - 1.0) * packed.x), 0.045, 1.0);
    float metallic_1 = (vertex_1.view_metallic.w * packed.y);
    const float3 _e60 = unit(vertex_1.view_metallic.xyz);
    const float3 _e61 = shade(base.xyz, _e43, _e60, metallic_1, roughness_1, ambient_1);
    return float4((_e61 + emission), base.w);
}

DetailVertex ConstructDetailVertex(float4 arg0, float4 arg1, float4 arg2, float4 arg3, float2 arg4, float4 arg5, float4 arg6, float arg7, float arg8) {
    DetailVertex ret = (DetailVertex)0;
    ret.position = arg0;
    ret.color = arg1;
    ret.normal_roughness = arg2;
    ret.view_metallic = arg3;
    ret.uv = arg4;
    ret.tangent = arg5;
    ret.emissive_occlusion = arg6;
    ret.normal_scale = arg7;
    ret.alpha_cutoff = arg8;
    return ret;
}

float4 indexed_surface(VisibilityMaterialOutput vertex_2, bool front_1)
{
    bool local_2 = (bool)0;

    if (!(front_1)) {
        local_2 = (vertex_2.surface.z != 2.0);
    } else {
        local_2 = true;
    }
    bool _e10 = local_2;
    float facing = (_e10 ? 1.0 : -1.0);
    DetailVertex material = ConstructDetailVertex(vertex_2.position, vertex_2.color, float4((vertex_2.normal_roughness.xyz * facing), vertex_2.normal_roughness.w), vertex_2.view_metallic, vertex_2.uv, (vertex_2.tangent * facing), vertex_2.emissive_occlusion, vertex_2.surface.x, vertex_2.surface.y);
    const float4 _e34 = detail_surface(material, vertex_2.metal_normal_uv, vertex_2.occlusion_emissive_uv);
    return _e34;
}

float4 fs_indexed_material(FragmentInput_fs_indexed_material fragmentinput_fs_indexed_material) : SV_Target0
{
    VisibilityMaterialOutput vertex = { fragmentinput_fs_indexed_material.position, fragmentinput_fs_indexed_material.color, fragmentinput_fs_indexed_material.normal_roughness, fragmentinput_fs_indexed_material.view_metallic, fragmentinput_fs_indexed_material.uv, fragmentinput_fs_indexed_material.tangent_1, fragmentinput_fs_indexed_material.emissive_occlusion, fragmentinput_fs_indexed_material.surface, fragmentinput_fs_indexed_material.metal_normal_uv_1, fragmentinput_fs_indexed_material.occlusion_emissive_uv_1 };
    bool front = fragmentinput_fs_indexed_material.front_2;
    bool local = (bool)0;

    const float4 _e2 = indexed_surface(vertex, front);
    if (!(front)) {
        local = (vertex.surface.z == 1.0);
    } else {
        local = false;
    }
    bool _e11 = local;
    if (_e11) {
        discard;
    }
    return float4(_e2.xyz, 1.0);
}
