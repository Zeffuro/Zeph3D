use anyhow::{Context, Result, ensure};

use crate::{
    AlphaMode, Draw, DrawTexture, Frame, HdrWorldSpriteMode, MAX_FRAME_VERTICES,
    MAX_LIGHTING_VERTICES, TextureHandle, TextureSampler, UI_TEXT_EFFECT, Vertex,
    include_triangles, validate_stream_vertex_budget,
};

pub type LightingMaterialBindings = ([TextureHandle; 5], [TextureSampler; 5]);

impl Draw {
    pub fn is_solid_hdr_material(self) -> bool {
        matches!(self.texture, Some(DrawTexture::SolidMaterial { .. }))
    }

    pub fn lighting_material_bindings(self) -> Option<LightingMaterialBindings> {
        if let Some(DrawTexture::SolidMaterial { white }) = self.texture {
            return Some(([white; 5], [TextureSampler::default(); 5]));
        }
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
        count <= MAX_FRAME_VERTICES
            && materials <= count
            && legacy_vertices <= MAX_LIGHTING_VERTICES - materials
            && frame.material_uvs.len() == materials,
        "invalid HDR material stream lengths"
    );
    if count == 0 && frame.draws.is_empty() {
        return Ok(());
    }
    let mut coverage = [0_u64; (MAX_FRAME_VERTICES / 3).div_ceil(64)];
    let mut covered = 0;
    let mut ui_vertices = 0;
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
        let sprite_mode = draw.hdr_world_sprite_mode();
        let sprite = sprite_mode.is_some();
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
            !draw.is_solid_hdr_material()
                && end as usize <= count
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
        if overlay {
            ui_vertices += draw.vertex_count as usize;
        }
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
                !sprite
                    || draw.alpha == AlphaMode::Opaque
                    || (draw.alpha == AlphaMode::Blend
                        && sprite_mode == Some(HdrWorldSpriteMode::Blend)),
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
                        let glyph_effect = draw.is_screen_overlay()
                            && draw.alpha == AlphaMode::Blend
                            && vertex.view_metallic[3] == UI_TEXT_EFFECT;
                        let uv = if glyph_effect {
                            valid_glyph_effect(vertex)
                        } else {
                            vertex.uv.iter().all(|v| (0.0..=1.0).contains(v))
                        };
                        let attributes = if particle {
                            vertex.normal_roughness[..3].iter().all(|v| v.is_finite())
                                && vertex.normal_roughness[3] == 0.0
                        } else if sprite {
                            draw.alpha == AlphaMode::Blend || vertex.color[3] == 1.0
                        } else {
                            w == 1.0 && (glyph_effect || vertex.color[3] == 1.0)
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
                    && detail.emissive_occlusion[..3]
                        .iter()
                        .all(|v| v.is_finite() && *v >= 0.0)
                    && (0.0..=1.0).contains(&detail.emissive_occlusion[3])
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
    validate_stream_vertex_budget(count, ui_vertices)
}

fn valid_glyph_effect(vertex: &Vertex) -> bool {
    let [rx, ry, _, _] = vertex.view_metallic;
    let [u0, v0, u1, v1] = vertex.normal_roughness;
    const EPSILON: f32 = 8.0 * f32::EPSILON;
    [[u0, u1, rx, vertex.uv[0]], [v0, v1, ry, vertex.uv[1]]]
        .into_iter()
        .all(|[min, max, radius, uv]| {
            (0.0..=1.0).contains(&min)
                && (min..=1.0).contains(&max)
                && (0.0..=1.0).contains(&radius)
                && (min - radius - EPSILON..=max + radius + EPSILON).contains(&uv)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MaterialDetailVertex, TextureSlots, Vertex};

    #[test]
    fn streamed_hdr_accepts_emissive_strength_above_one_and_keeps_occlusion_normalized() {
        let mut textures = TextureSlots::default();
        let texture = textures.insert(());
        let draw = Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: texture,
                metallic_roughness: texture,
                normal: texture,
                occlusion: texture,
                emissive: texture,
                samplers: [TextureSampler::default(); 5],
                separate_uvs: true,
            }),
            alpha: AlphaMode::Opaque,
        };
        let check = |emissive_occlusion| {
            validate(
                &Frame {
                    clear: [0.0, 0.0, 0.0, 1.0],
                    vertices: &[Vertex {
                        clip_position: [0.0, 0.0, 0.0, 1.0],
                        color: [1.0; 4],
                        normal_roughness: [0.0, 0.0, 1.0, 1.5],
                        ..Default::default()
                    }; 3],
                    material_details: &[MaterialDetailVertex {
                        emissive_occlusion,
                        ..Default::default()
                    }; 3],
                    material_uvs: &[Default::default(); 3],
                    draws: &[draw],
                    lighting: None,
                    project_surfaces: &[],
                    terrain: None,
                    radiance_2d: None,
                    visibility: None,
                },
                0,
            )
        };
        assert!(check([0.0, 4.5, 16.25, 1.0]).is_ok());
        for invalid in [-0.125, f32::NAN, f32::INFINITY] {
            assert!(check([0.0, invalid, 16.25, 1.0]).is_err());
        }
        for invalid in [-0.125, 1.125, f32::NAN, f32::INFINITY] {
            assert!(check([0.0, 4.5, 16.25, invalid]).is_err());
        }
    }

    #[test]
    fn projected_glyph_effects_accept_translucency_and_padded_coordinates() {
        let mut textures = TextureSlots::default();
        let texture = textures.insert(());
        let draw = Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: Some(DrawTexture::ScreenOverlay(Some(texture))),
            alpha: AlphaMode::Blend,
        };
        let v = Vertex {
            clip_position: [0.0, 0.0, 0.99, 1.0],
            color: [0.0, 0.0, 0.0, 0.8],
            uv: [-0.01, 0.03],
            normal_roughness: [0.0, 0.02, 0.1, 0.2],
            view_metallic: [0.01, 0.01, 0.0, UI_TEXT_EFFECT],
        };
        let validate_vertices = |vertex| {
            validate(
                &Frame {
                    clear: [0.0, 0.0, 0.0, 1.0],
                    vertices: &[vertex; 3],
                    material_details: &[],
                    material_uvs: &[],
                    draws: &[draw],
                    lighting: None,
                    project_surfaces: &[],
                    terrain: None,
                    radiance_2d: None,
                    visibility: None,
                },
                0,
            )
        };
        assert!(validate_vertices(v).is_ok());
        assert!(
            validate_vertices(Vertex {
                uv: [-0.03, 0.03],
                ..v
            })
            .is_err()
        );
    }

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
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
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
    fn hdr_world_sprite_cutout_requires_opaque_depth_and_keeps_sampler_selection() {
        let mut textures = TextureSlots::default();
        let texture = textures.insert(());
        for variant in [
            DrawTexture::WorldCutoutSprite(texture),
            DrawTexture::WorldAtlasSprite(texture),
        ] {
            let draw = Draw {
                first_vertex: 0,
                vertex_count: 3,
                texture: Some(variant),
                alpha: AlphaMode::Opaque,
            };
            assert_eq!(
                draw.hdr_world_sprite_mode(),
                Some(HdrWorldSpriteMode::Cutout)
            );
            assert!(draw.writes_hdr_composition_depth());
            assert!(draw.textures().eq([texture]));
            let standard_variant = if variant == DrawTexture::WorldAtlasSprite(texture) {
                DrawTexture::AtlasSprite(texture)
            } else {
                DrawTexture::Sprite(texture)
            };
            let standard_draw = Draw {
                texture: Some(standard_variant),
                ..draw
            };
            assert_eq!(draw.sprite_sampler(), standard_draw.sprite_sampler());
            let frame = Frame {
                clear: [0.0, 0.0, 0.0, 1.0],
                vertices: &[Vertex {
                    clip_position: [0.0, 0.0, 0.5, 1.0],
                    color: [1.0; 4],
                    ..Default::default()
                }; 3],
                material_details: &[],
                material_uvs: &[],
                draws: &[draw],
                lighting: None,
                project_surfaces: &[],
                terrain: None,
                radiance_2d: None,
                visibility: None,
            };
            assert!(frame.validate().is_err());
            assert!(validate(&frame, 0).is_ok());
            for alpha in [AlphaMode::Blend, AlphaMode::Mask, AlphaMode::Coverage] {
                assert!(
                    validate(
                        &Frame {
                            draws: &[Draw { alpha, ..draw }],
                            ..frame
                        },
                        0
                    )
                    .is_err()
                );
            }
        }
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
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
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
