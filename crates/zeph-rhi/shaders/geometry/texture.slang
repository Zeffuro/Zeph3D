[[vk::binding(0, 0)]] Texture2D<float4> albedo_texture;
[[vk::binding(1, 0)]] SamplerState albedo_sampler;

struct VertexInput
{
    [[vk::location(0)]] float4 position : POSITION;
    [[vk::location(1)]] float4 color : COLOR0;
    [[vk::location(2)]] float2 uv : TEXCOORD0;
    [[vk::location(3)]] float4 auxiliary : TEXCOORD1;
    [[vk::location(4)]] float4 bounds : TEXCOORD2;
};

struct RasterVertex
{
    float4 position : SV_Position;
    [[vk::location(0)]] float4 color : COLOR0;
    [[vk::location(1)]] float2 uv : TEXCOORD0;
    [[vk::location(2)]] nointerpolation float3 outline : TEXCOORD1;
    [[vk::location(3)]] nointerpolation float4 bounds : TEXCOORD2;
};

[shader("vertex")]
RasterVertex vs_main(VertexInput vertex)
{
    RasterVertex output;
    output.position = vertex.position;
    output.color = vertex.color;
    output.uv = vertex.uv;
    output.outline = vertex.auxiliary.xyw;
    output.bounds = vertex.bounds;
    return output;
}

[shader("fragment")]
float4 fs_main(RasterVertex vertex) : SV_Target0
{
    float2 dx = ddx(vertex.uv);
    float2 dy = ddy(vertex.uv);
    if (vertex.outline.z == -2.0)
    {
        uint width, height;
        albedo_texture.GetDimensions(width, height);
        float2 size = float2(width, height);
        float radius = vertex.outline.x;
        bool pixelated = vertex.outline.y != 0.0;
        float2 padding = (radius + (pixelated ? 0.5 : 0.0)) / size;
        float4 bounds = vertex.bounds;
        float2 span = bounds.zw - bounds.xy + 2.0 * padding;
        float2 uv = bounds.xy - padding + vertex.uv * span;
        float2 grad_x = dx * span;
        float2 grad_y = dy * span;
        if (all(uv >= bounds.xy) && all(uv <= bounds.zw)
            && albedo_texture.SampleGrad(albedo_sampler, uv, grad_x, grad_y).a >= 0.5)
            discard;
        int2 low = int2(ceil(bounds.xy * size - 0.501));
        int2 high = int2(floor(bounds.zw * size - 0.499));
        float2 p = pixelated ? floor(uv * size) : uv * size - 0.5;
        int2 first = max(low, int2(ceil(p - radius)));
        int2 last = min(high, int2(floor(p + radius)));
        bool minified = max(length(grad_x * size), length(grad_y * size)) > 1.0;
        for (int y = first.y; y <= last.y; y++)
        {
            for (int x = first.x; x <= last.x; x++)
            {
                int2 q = int2(x, y);
                float2 delta = float2(q) - p;
                if (dot(delta, delta) <= radius * radius)
                {
                    float alpha = minified
                        ? albedo_texture.SampleGrad(albedo_sampler, (float2(q) + 0.5) / size, grad_x, grad_y).a
                        : albedo_texture.Load(int3(q, 0)).a;
                    if (alpha >= 0.5)
                        return vertex.color;
                }
            }
        }
        discard;
    }
    float4 color = vertex.color * albedo_texture.SampleGrad(albedo_sampler, vertex.uv, dx, dy);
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
