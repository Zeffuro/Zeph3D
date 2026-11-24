use anyhow::{Context, Result, ensure};

use crate::{
    AlphaMode, Draw, DrawTexture, Frame, MAX_LIGHTING_VERTICES, MAX_VERTICES, TextureHandle,
    TextureSampler, include_triangles,
};

pub type LightingMaterialBindings = ([TextureHandle; 5], [TextureSampler; 5]);

impl Draw {
    pub fn lighting_material_bindings(self) -> Option<LightingMaterialBindings> {
        let Some(DrawTexture::DetailedMaterial {
            base_color,
            metallic_roughness,
            normal,
            occlusion,
            emissive,
            samplers,
            separate_uvs: true,
        }) = self.texture
        else {
            return None;
        };
        Some((
            [base_color, metallic_roughness, normal, occlusion, emissive],
            samplers,
        ))
    }
}

impl AlphaMode {
    pub fn lighting_code(self) -> f32 {
        match self {
            Self::Opaque => 0.0,
            Self::Mask | Self::Coverage => 1.0,
            Self::Blend => 2.0,
        }
    }
}

pub(super) fn validate(frame: &Frame<'_>, legacy_vertices: usize) -> Result<()> {
    let count = frame.vertices.len();
    let materials = frame.material_details.len();
    ensure!(
        count <= MAX_VERTICES
            && materials <= count
            && legacy_vertices <= MAX_LIGHTING_VERTICES - materials
            && frame.material_uvs.len() == materials,
        "invalid HDR material stream lengths"
    );
    if count == 0 && frame.draws.is_empty() {
        return Ok(());
    }
    let mut coverage = [0_u64; (MAX_VERTICES / 3).div_ceil(64)];
    let mut covered = 0;
    let mut phase = 0;
    let mut blending = false;
    for draw in frame.draws {
        let end = draw
            .first_vertex
            .checked_add(draw.vertex_count)
            .context("HDR material draw range overflow")?;
        let overlay = draw.is_hdr_overlay();
        let particle = draw.is_particle();
        let guide = draw.is_hdr_world_guide();
        let sprite = draw.hdr_world_sprite().is_some();
        let material = draw.lighting_material_bindings().is_some();
        let draw_phase = if overlay {
            3
        } else if draw.alpha == AlphaMode::Blend {
            2
        } else if guide {
            1
        } else {
            0
        };
        ensure!(
            end as usize <= count
                && draw.first_vertex.is_multiple_of(3)
                && draw.vertex_count.is_multiple_of(3)
                && draw.vertex_count != 0
                && (overlay || particle || material || guide || sprite)
                && draw_phase >= phase
                && include_triangles(&mut coverage, draw.first_vertex / 3, end / 3),
            "invalid HDR draw order or range"
        );
        phase = draw_phase;
        blending |= !overlay && draw.alpha == AlphaMode::Blend;
        let range = draw.first_vertex as usize..end as usize;
        covered += draw.vertex_count as usize;
        if guide {
            ensure!(
                range.start >= materials
                    && frame.vertices[range].iter().all(|vertex| {
                        vertex.clip_position.iter().all(|value| value.is_finite())
                            && vertex.color.iter().all(|value| (0.0..=1.0).contains(value))
                            && vertex.color[3] == 1.0
                    }),
                "invalid HDR world guide vertex"
            );
            continue;
        }
        if !material {
            ensure!(
                !sprite || matches!(draw.alpha, AlphaMode::Opaque | AlphaMode::Blend),
                "invalid HDR world sprite alpha mode"
            );
            ensure!(
                range.start >= materials
                    && frame.vertices[range].iter().all(|vertex| {
                        let [x, y, z, w] = vertex.clip_position;
                        let projected = x.is_finite()
                            && y.is_finite()
                            && w.is_finite()
                            && if sprite {
                                z.is_finite()
                            } else {
                                w > 0.0 && (0.0..=w).contains(&z)
                            };
                        let color = vertex.color.iter().all(|v| (0.0..=1.0).contains(v));
                        let uv = vertex.uv.iter().all(|v| (0.0..=1.0).contains(v));
                        let attributes = if particle {
                            vertex.normal_roughness[..3].iter().all(|v| v.is_finite())
                                && vertex.normal_roughness[3] == 0.0
                        } else if sprite {
                            draw.alpha == AlphaMode::Blend || vertex.color[3] == 1.0
                        } else {
                            w == 1.0 && vertex.color[3] == 1.0
                        };
                        projected && color && uv && attributes
                    }),
                "invalid HDR projected vertex"
            );
            continue;
        }
        ensure!(
            range.end <= materials,
            "HDR material draw exceeds attribute prefix"
        );
        for ((vertex, detail), uvs) in frame.vertices[range.clone()]
            .iter()
            .zip(&frame.material_details[range.clone()])
            .zip(&frame.material_uvs[range])
        {
            let [side, alpha, _, metallic] = vertex.view_metallic;
            let [x, y, z, roughness] = vertex.normal_roughness;
            ensure!(
                vertex.clip_position[..3].iter().all(|v| v.is_finite())
                    && vertex.clip_position[3] == 1.0
                    && (0.98..=1.02).contains(&(x * x + y * y + z * z))
                    && (1.0..=2.0).contains(&roughness)
                    && vertex.color.iter().all(|v| (0.0..=1.0).contains(v))
                    && matches!(side, 0.0 | 1.0 | 2.0)
                    && alpha == draw.alpha.lighting_code()
                    && (0.0..=1.0).contains(&metallic)
                    && detail.tangent.iter().all(|v| v.is_finite())
                    && detail
                        .emissive_occlusion
                        .iter()
                        .all(|v| (0.0..=1.0).contains(v))
                    && detail.alpha_cutoff.is_finite()
                    && detail.alpha_cutoff >= 0.0
                    && detail.normal_scale.is_finite()
                    && vertex
                        .uv
                        .iter()
                        .chain(&uvs.metallic_roughness)
                        .chain(&uvs.normal)
                        .chain(&uvs.occlusion)
                        .chain(&uvs.emissive)
                        .all(|v| v.is_finite()),
                "invalid HDR material vertex"
            );
        }
    }
    ensure!(covered == count, "HDR draws must cover all vertices");
    ensure!(
        !blending || frame.clear[3] == 1.0,
        "HDR blending requires an opaque background"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MaterialDetailVertex, TextureSlots, Vertex};

    #[test]
    fn world_sprites_allow_homogeneous_clipping_and_require_the_hdr_suffix() {
        let mut textures = TextureSlots::default();
        let texture = textures.insert(());
        let sprite = Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: Some(DrawTexture::WorldSprite(texture)),
            alpha: AlphaMode::Blend,
        };
        let vertices = [Vertex {
            clip_position: [0.0, 0.0, 2.0, -0.5],
            color: [0.4, 0.8, 1.0, 0.5],
            ..Default::default()
        }; 3];
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            material_details: &[],
            material_uvs: &[],
            draws: &[sprite],
            lighting: None,
            visibility: None,
        };
        assert!(validate(&frame, 0).is_ok());
        assert!(frame.validate().is_err());
        for alpha in [AlphaMode::Opaque, AlphaMode::Mask, AlphaMode::Coverage] {
            assert!(
                validate(
                    &Frame {
                        draws: &[Draw { alpha, ..sprite }],
                        ..frame
                    },
                    0
                )
                .is_err()
            );
        }
        assert!(
            validate(
                &Frame {
                    material_details: &[MaterialDetailVertex::default(); 3],
                    material_uvs: &[Default::default(); 3],
                    ..frame
                },
                0
            )
            .is_err()
        );
    }

    #[test]
    fn projected_draws_use_a_separate_vertex_suffix_and_overlay_is_last() {
        let valid = Vertex {
            clip_position: [0.0, 0.0, 0.5, 1.0],
            color: [1.0; 4],
            ..Default::default()
        };
        let vertices = [valid; 6];
        let particle = Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: None,
            alpha: AlphaMode::Blend,
        };
        let overlay = Draw {
            first_vertex: 3,
            alpha: AlphaMode::Opaque,
            ..particle
        };
        let draws = [particle, overlay];
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            material_details: &[],
            material_uvs: &[],
            draws: &draws,
            lighting: None,
            visibility: None,
        };
        assert!(validate(&frame, 0).is_ok());
        assert!(
            validate(
                &Frame {
                    draws: &[overlay, particle],
                    ..frame
                },
                0
            )
            .is_err()
        );
        assert!(
            validate(
                &Frame {
                    material_details: &[MaterialDetailVertex::default(); 3],
                    material_uvs: &[Default::default(); 3],
                    ..frame
                },
                0
            )
            .is_err()
        );
        let mut broken = vertices;
        broken[0].normal_roughness[0] = f32::NAN;
        let invalid = Frame {
            vertices: &broken,
            ..frame
        };
        assert!(validate(&invalid, 0).is_err());
    }
}
