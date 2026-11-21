struct Material
{
    float4 tint;
    float2 uv_scale;
    float2 uv_bias;
};

[[vk::binding(0, 1)]] Texture2D<float4> albedo;
[[vk::binding(1, 1)]] SamplerState albedo_sampler;
[[vk::binding(2, 1)]] ConstantBuffer<Material> material;

struct VertexOutput
{
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

[shader("vertex")]
VertexOutput vertex_main(uint index : SV_VertexID)
{
    VertexOutput output;
    output.uv = float2((index << 1) & 2, index & 2);
    output.position = float4(output.uv * 2 - 1, 0, 1);
    return output;
}

[shader("fragment")]
float4 fragment_main(VertexOutput input) : SV_Target
{
    float2 uv = input.uv * material.uv_scale + material.uv_bias;
    return albedo.Sample(albedo_sampler, uv) * material.tint;
}
