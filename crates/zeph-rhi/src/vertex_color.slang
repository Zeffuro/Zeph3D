struct RasterInput
{
    [[vk::location(0)]] float4 clipPosition : POSITION;
    [[vk::location(1)]] float4 color : COLOR0;
    [[vk::location(3)]] float4 normalRoughness : TEXCOORD0;
    [[vk::location(4)]] float4 viewMetallic : TEXCOORD1;
};

struct RasterVertex
{
    float4 position : SV_Position;
    [[vk::location(0)]] float4 color : COLOR0;
    [[vk::location(1)]] float4 normalRoughness : TEXCOORD0;
    [[vk::location(2)]] float4 viewMetallic : TEXCOORD1;
};

[shader("vertex")]
RasterVertex vs_main(RasterInput input)
{
    RasterVertex output;
    output.position = input.clipPosition;
    output.color = input.color;
    output.normalRoughness = input.normalRoughness;
    output.viewMetallic = input.viewMetallic;
    return output;
}

float3 unit(float3 v)
{
    return v * rsqrt(max(dot(v, v), 1e-10));
}

float smith(float nDotDirection, float k)
{
    return nDotDirection / (nDotDirection * (1.0 - k) + k);
}

float3 shade(float3 albedo, float3 normal, float3 view, float metallic, float roughness)
{
    float3 light = normalize(float3(-0.42, 0.62, 0.67));
    float3 halfway = unit(view + light);
    float nDotL = max(dot(normal, light), 0.0);
    float nDotV = max(dot(normal, view), 0.0);
    float nDotH = max(dot(normal, halfway), 0.0);
    float vDotH = saturate(dot(view, halfway));
    float pi = 3.14159265;

    float alpha = roughness * roughness;
    float alpha2 = alpha * alpha;
    float denominator = (nDotH * nDotH) * (alpha2 - 1.0) + 1.0;
    float distribution = alpha2 / (pi * denominator * denominator);
    float k = (roughness + 1.0) * (roughness + 1.0) * 0.125;
    float visibility = smith(nDotL, k) * smith(nDotV, k);
    float3 f0 = lerp(float3(0.04), albedo, metallic);
    float schlick = 1.0 - vDotH;
    float schlick2 = schlick * schlick;
    float3 fresnel = f0 + (1.0 - f0) * (schlick2 * schlick2 * schlick);

    float3 specular = fresnel * (distribution * visibility / max(4.0 * nDotV * nDotL, 1e-4));
    float3 diffuse = (1.0 - fresnel) * (1.0 - metallic) * albedo / pi;
    return 0.13 * albedo + (diffuse + specular) * (nDotL * 2.8);
}

[shader("fragment")]
float4 fs_main(RasterVertex vertex) : SV_Target0
{
    float mode = vertex.normalRoughness.w;
    if (abs(mode) < 0.5)
        return vertex.color;
    float3 normal = unit(vertex.normalRoughness.xyz);
    if (mode < 0.0)
        return float4(normal * 0.5 + 0.5, 1.0);
    float roughness = clamp(mode - 1.0, 0.045, 1.0);
    float3 surface = shade(vertex.color.rgb, normal, unit(vertex.viewMetallic.xyz), vertex.viewMetallic.w, roughness);
    return float4(surface, vertex.color.a);
}
