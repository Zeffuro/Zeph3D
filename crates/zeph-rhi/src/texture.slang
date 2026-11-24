[[vk::binding(0, 0)]] Texture2D<float4> albedo_texture;
[[vk::binding(1, 0)]] SamplerState albedo_sampler;

struct VertexInput
{
    [[vk::location(0)]] float4 position : POSITION;
    [[vk::location(1)]] float4 color : COLOR0;
    [[vk::location(2)]] float2 uv : TEXCOORD0;
};

struct RasterVertex
{
    float4 position : SV_Position;
    [[vk::location(0)]] float4 color : COLOR0;
    [[vk::location(1)]] float2 uv : TEXCOORD0;
};

[shader("vertex")]
RasterVertex vs_main(VertexInput vertex)
{
    RasterVertex output;
    output.position = vertex.position;
    output.color = vertex.color;
    output.uv = vertex.uv;
    return output;
}

[shader("fragment")]
float4 fs_main(RasterVertex vertex) : SV_Target0
{
    float4 color = vertex.color * albedo_texture.Sample(albedo_sampler, vertex.uv);
    if (color.a < 0.5)
        discard;
    return float4(color.rgb, 1.0);
}

[shader("fragment")]
float4 fs_blend(RasterVertex vertex) : SV_Target0
{
    return vertex.color * albedo_texture.Sample(albedo_sampler, vertex.uv);
}
