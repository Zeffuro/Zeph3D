// @param threshold float 0.60
// @param ink color 0.034 0.058 0.14 1.0
// @param hatching bool true

fn surface(input: Surface, params: Params) -> vec3f {
    let band = step(params.threshold, input.light - 0.32 * input.uv.y);
    let lit = mix(input.color.rgb, vec3f(0.94, 0.61, 0.24), 0.45);
    let shade = mix(params.ink.rgb, input.color.rgb, 0.25);
    let stripe = step(0.27, fract((input.uv.x + input.uv.y * 0.72) * 23.0));
    let hatch = select(1.0, mix(0.40, 1.0, stripe), params.hatching);
    return mix(shade * hatch, lit, band);
}
