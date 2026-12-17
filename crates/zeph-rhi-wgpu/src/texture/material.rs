use zeph_rhi::{AlphaMode, Draw};

pub(crate) fn material_runs(draws: &[Draw], include_blend: bool) -> impl Iterator<Item = &Draw> {
    let mut previous: Option<&Draw> = None;
    draws.iter().filter(move |&draw| {
        if (!include_blend && draw.alpha == AlphaMode::Blend)
            || previous.is_some_and(|last| last.texture == draw.texture)
        {
            return false;
        }
        previous = Some(draw);
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_rhi::{DrawTexture, TextureHandle, TextureSampler, TextureSlots};

    #[test]
    fn material_runs_preserve_each_texture_and_sampler_change_in_order() {
        let mut slots = TextureSlots::default();
        let base = slots.insert(());
        let other = slots.insert(());
        let material = |handles: [TextureHandle; 5], samplers| {
            let [base_color, metallic_roughness, normal, occlusion, emissive] = handles;
            Draw {
                first_vertex: 0,
                vertex_count: 3,
                texture: Some(DrawTexture::DetailedMaterial {
                    base_color,
                    metallic_roughness,
                    normal,
                    occlusion,
                    emissive,
                    samplers,
                    separate_uvs: true,
                }),
                alpha: AlphaMode::Opaque,
            }
        };
        let original = material([base; 5], [TextureSampler::default(); 5]);
        for index in 0..5 {
            let mut handles = [base; 5];
            handles[index] = other;
            let mut samplers = [TextureSampler::default(); 5];
            samplers[index] = TextureSampler::trilinear();
            for changed in [
                material(handles, [TextureSampler::default(); 5]),
                material([base; 5], samplers),
            ] {
                let draws = [original, original, changed, changed, original];
                let prepared = material_runs(&draws, true).map(|draw| draw.texture);
                assert!(prepared.eq([original.texture, changed.texture, original.texture]));
            }
        }
    }

    #[test]
    fn material_runs_filter_blends_before_selecting_the_first_draw() {
        let white = TextureSlots::default().insert(());
        let mut draws = vec![
            Draw {
                first_vertex: 0,
                vertex_count: 3,
                texture: Some(DrawTexture::SolidMaterial { white }),
                alpha: AlphaMode::Blend,
            };
            810
        ];
        assert_eq!(material_runs(&draws, false).count(), 0);
        for (index, draw) in draws.iter_mut().enumerate().skip(1) {
            draw.first_vertex = index as u32 * 3;
            draw.alpha = AlphaMode::Opaque;
        }
        let first = |include_blend| {
            material_runs(&draws, include_blend)
                .map(|draw| draw.first_vertex)
                .collect::<Vec<_>>()
        };
        assert_eq!(first(true), [0]);
        assert_eq!(first(false), [3]);
    }
}
