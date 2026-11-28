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

struct BlendVertexInput
{
    [[vk::location(0)]] float4 position : POSITION;
    [[vk::location(1)]] float4 color : COLOR0;
    [[vk::location(2)]] float2 uv : TEXCOORD0;
    [[vk::location(3)]] float4 bounds : TEXCOORD1;
    [[vk::location(4)]] float4 effect : TEXCOORD2;
};

struct BlendVertex
{
    float4 position : SV_Position;
    [[vk::location(0)]] float4 color : COLOR0;
    [[vk::location(1)]] float2 uv : TEXCOORD0;
    [[vk::location(2)]] nointerpolation float4 bounds : TEXCOORD1;
    [[vk::location(3)]] nointerpolation float2 radii : TEXCOORD2;
};

[shader("vertex")]
BlendVertex vs_blend(BlendVertexInput vertex)
{
    BlendVertex output;
    output.position = vertex.position;
    output.color = vertex.color;
    output.uv = vertex.uv;
    output.bounds = vertex.bounds;
    output.radii = vertex.effect.w == 2.0 ? vertex.effect.xy : float2(0.0, 0.0);
    return output;
}

float outline_sample(float2 uv, float4 bounds)
{
    if (any(uv < bounds.xy) || any(uv > bounds.zw))
        return 0.0;
    return albedo_texture.SampleLevel(albedo_sampler, uv, 0.0).a;
}

[shader("fragment")]
float4 fs_blend(BlendVertex vertex) : SV_Target0
{
    float2 dx = ddx(vertex.uv);
    float2 dy = ddy(vertex.uv);
    if (vertex.radii.x > 0.0)
    {
        static const float2 directions[8] = {
            float2(1.0, 0.0), float2(0.707107, 0.707107),
            float2(0.0, 1.0), float2(-0.707107, 0.707107),
            float2(-1.0, 0.0), float2(-0.707107, -0.707107),
            float2(0.0, -1.0), float2(0.707107, -0.707107),
        };
        float coverage = outline_sample(vertex.uv, vertex.bounds);
        for (int ring = 1; ring <= 2; ring++)
        {
            float2 radius = vertex.radii * (float(ring) * 0.5);
            for (int i = 0; i < 8; i++)
                coverage = max(coverage, outline_sample(vertex.uv + directions[i] * radius, vertex.bounds));
        }
        return float4(vertex.color.rgb, vertex.color.a * coverage);
    }
    return vertex.color * albedo_texture.SampleGrad(albedo_sampler, vertex.uv, dx, dy);
}
