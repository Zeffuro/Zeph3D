use std::sync::Arc;

use anyhow::{Result, ensure};
use glam::{Mat4, Quat, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, Texture};
use zeph_rhi::{AlphaMode, Extent, Vertex};
use zeph_scene::{DrawInstance, Visual};

use crate::geometry::{QUAD_VERTICES, quad};
use crate::{
    materials::View,
    picking::{cursor_ndc, triangle_hit},
    presenter::{SurfaceKind, SurfaceRange},
};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Hybrid {
    pub mesh: AssetId,
    pub texture: AssetId,
    pub spin_radians_per_second: f32,
    pub sprites: Vec<WorldSprite>,
    #[serde(skip)]
    pub pick_texture: Option<Arc<SpriteTexture>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpriteAlphaMode {
    #[default]
    Opaque,
    Blend,
}

impl SpriteAlphaMode {
    fn is_opaque(&self) -> bool {
        *self == Self::Opaque
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorldSprite {
    pub position: [f32; 3],
    pub size: [f32; 2],
    #[serde(default = "white", skip_serializing_if = "is_white")]
    pub tint: [f32; 4],
    #[serde(default, skip_serializing_if = "SpriteAlphaMode::is_opaque")]
    pub alpha_mode: SpriteAlphaMode,
}

fn white() -> [f32; 4] {
    [1.0; 4]
}

fn is_white(tint: &[f32; 4]) -> bool {
    *tint == white()
}

impl WorldSprite {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.position
                .iter()
                .all(|value| (-100.0..=100.0).contains(value))
                && self
                    .size
                    .iter()
                    .all(|value| (0.001..=100.0).contains(value)),
            "hybrid sprite position or size outside the supported range"
        );
        ensure!(
            self.tint.iter().all(|value| (0.0..=1.0).contains(value)),
            "hybrid sprite tint must be finite linear RGBA in 0..=1"
        );
        ensure!(
            !self.alpha_mode.is_opaque() || self.tint[3] == 1.0,
            "fractional sprite opacity requires blend mode"
        );
        Ok(())
    }
}

impl Hybrid {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.spin_radians_per_second.is_finite(),
            "scene rotation must be finite"
        );
        ensure!(
            (1..=64).contains(&self.sprites.len()),
            "hybrid scene must contain 1 to 64 sprites"
        );
        for sprite in &self.sprites {
            sprite.validate()?;
        }
        Ok(())
    }

    pub fn blended_sprites(&self) -> u64 {
        self.sprites
            .iter()
            .enumerate()
            .fold(0, |mask, (index, sprite)| {
                mask | (u64::from(sprite.alpha_mode == SpriteAlphaMode::Blend) << index)
            })
    }
}

#[derive(Debug)]
pub(super) struct SpriteTexture {
    pub opaque: bool,
    size: [u32; 2],
    transparent: Vec<u64>,
}

impl SpriteTexture {
    pub fn validate_mode(&self, mode: SpriteAlphaMode) -> Result<()> {
        ensure!(
            mode == SpriteAlphaMode::Blend || self.opaque,
            "opaque world sprites require an opaque texture"
        );
        Ok(())
    }

    pub fn new(texture: &Texture) -> Result<Self> {
        Self::with_alpha_cutoff(texture, 1)
    }

    pub(super) fn with_alpha_cutoff(texture: &Texture, cutoff: u8) -> Result<Self> {
        let pixels = texture.transcode(false)?;
        let opaque = pixels
            .mips
            .iter()
            .all(|mip| mip.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255));
        let base = pixels.mips[0].as_chunks::<4>().0;
        let mut transparent = Vec::new();
        for (index, _) in base
            .iter()
            .enumerate()
            .filter(|(_, pixel)| pixel[3] < cutoff)
        {
            if transparent.is_empty() {
                transparent.resize(base.len().div_ceil(64), 0);
            }
            transparent[index / 64] |= 1 << (index % 64);
        }
        Ok(Self {
            opaque,
            size: texture.dimensions(),
            transparent,
        })
    }

    pub(super) fn covers(&self, uv: [f64; 2]) -> bool {
        if self.transparent.is_empty() {
            return true;
        }
        let [x, y] = std::array::from_fn(|i| {
            let size = self.size[i] as usize;
            ((uv[i] * size as f64) as usize).min(size - 1)
        });
        let index = y * self.size[0] as usize + x;
        self.transparent[index / 64] & (1 << (index % 64)) == 0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PickTarget {
    Mesh,
    Sprite(u32),
}

pub(super) fn append_sprites(
    scene: &Hybrid,
    instances: &[DrawInstance],
    view: View,
    rotation: Quat,
    selected: Option<PickTarget>,
    vertices: &mut Vec<Vertex>,
    mut add_surface: impl FnMut(SurfaceRange, Option<Vec3>),
) {
    for instance in instances {
        let Visual::Sprite(index) = instance.visual else {
            continue;
        };
        let sprite = scene.sprites[index as usize];
        let [width, height] = sprite.size;
        let position = Vec3::from_array(sprite.position);
        let transform = Mat4::from_scale_rotation_translation(
            Vec3::new(width * 0.5, height * 0.5, 1.0),
            rotation,
            position,
        );
        let start = vertices.len();
        quad(view.clip * transform, vertices);
        let mut tint = sprite.tint;
        if selected == Some(PickTarget::Sprite(index)) {
            tint[1] *= 0.75;
            tint[2] *= 0.33;
        }
        for vertex in &mut vertices[start..] {
            vertex.color = tint;
        }
        let alpha = if sprite.alpha_mode.is_opaque() {
            AlphaMode::Opaque
        } else {
            AlphaMode::Blend
        };
        add_surface(
            SurfaceRange {
                start: start as u32,
                end: vertices.len() as u32,
                kind: SurfaceKind::Sprite(alpha),
                separate_uvs: false,
                indexed_solid: false,
            },
            (alpha == AlphaMode::Blend).then_some(position),
        );
    }
}

pub(super) fn highlight_mesh(color: &mut [f32; 4]) {
    color[0] = 0.9;
    color[1] *= 0.72;
}

pub(super) fn pick(
    vertices: &[Vertex],
    mesh_vertices: usize,
    extent: Extent,
    cursor: [f64; 2],
    blended: u64,
    texture: Option<&SpriteTexture>,
) -> Option<PickTarget> {
    let ndc = cursor_ndc(extent, cursor)?;
    let mut best = 0.0;
    let mut best_blended = false;
    let mut selected = None;
    for (index, triangle) in vertices.as_chunks::<3>().0.iter().enumerate() {
        let Some((depth, weights)) = triangle_hit(
            triangle.map(|vertex| Vec4::from_array(vertex.clip_position)),
            ndc,
        ) else {
            continue;
        };
        let first = index * 3;
        let (target, blend) = if first < mesh_vertices {
            (PickTarget::Mesh, false)
        } else {
            let sprite = ((first - mesh_vertices) / QUAD_VERTICES) as u32;
            (PickTarget::Sprite(sprite), blended & (1 << sprite) != 0)
        };
        if depth < best || (depth == best && !best_blended) {
            continue;
        }
        if blend {
            if triangle[0].color[3] == 0.0 {
                continue;
            }
            let uv = std::array::from_fn(|i| {
                triangle
                    .iter()
                    .zip(weights.to_array())
                    .map(|(vertex, weight)| f64::from(vertex.uv[i]) * weight)
                    .sum()
            });
            if texture.is_some_and(|texture| !texture.covers(uv)) {
                continue;
            }
        }
        best = depth;
        best_blended = blend;
        selected = Some(target);
    }
    selected
}

#[cfg(test)]
mod tests {
    use glam::DVec2;

    use super::*;
    use crate::picking::depth_at;

    #[test]
    fn picking_respects_depth_and_the_near_plane_at_the_cursor() {
        let tri = [
            Vec4::new(-1.0, -1.0, 0.5, 1.0),
            Vec4::new(1.0, -1.0, 0.5, 1.0),
            Vec4::new(0.0, 1.0, 1.5, 1.0),
        ];
        assert!(depth_at(tri, DVec2::new(0.0, 0.9)).is_none());
        assert_eq!(depth_at(tri, DVec2::new(0.0, -0.5)), Some(0.75));
        assert!(depth_at(tri, DVec2::new(1.0, 0.0)).is_none());

        let mut vertices = Vec::new();
        for depth in [0.5, 0.1, 0.1, 0.8, 0.8] {
            vertices.extend(tri.map(|p| Vertex {
                clip_position: [p.x, p.y, depth, p.w],
                ..Default::default()
            }));
        }
        let extent = Extent {
            width: 100,
            height: 100,
        };
        assert_eq!(
            pick(&vertices[..9], 3, extent, [50.0; 2], 0, None),
            Some(PickTarget::Mesh)
        );
        assert_eq!(
            pick(&vertices, 3, extent, [50.0; 2], 0, None),
            Some(PickTarget::Sprite(1))
        );
        assert_eq!(pick(&vertices, 3, extent, [10.0, 0.0], 0, None), None);
    }

    #[test]
    fn coplanar_sprites_follow_the_depth_buffers_first_draw_tie_rule() {
        let mut vertices = Vec::new();
        for half in [1.0, 1.5] {
            let corners = [[-half, half], [-half, -half], [half, -half], [half, half]];
            for index in [0, 1, 2, 0, 2, 3] {
                let [x, y] = corners[index];
                vertices.push(Vertex {
                    clip_position: [x, y, 0.1, 3.699_999_8],
                    ..Default::default()
                });
            }
        }
        let extent = Extent {
            width: 960,
            height: 600,
        };
        assert_eq!(
            pick(&vertices, 0, extent, [390.0, 230.0], 0, None),
            Some(PickTarget::Sprite(0))
        );
    }

    #[test]
    fn fractional_sprites_follow_draw_ties_and_allow_hits_through_holes() {
        let mut vertices = Vec::new();
        for depth in [0.3, 0.6, 0.6] {
            quad(
                Mat4::from_translation(Vec3::new(0.0, 0.0, depth)),
                &mut vertices,
            );
        }
        let extent = Extent {
            width: 100,
            height: 100,
        };
        let texture = SpriteTexture {
            opaque: false,
            size: [2, 1],
            transparent: vec![1],
        };
        let sample =
            |vertices: &[Vertex], x| pick(vertices, 0, extent, [x, 50.0], 0b110, Some(&texture));
        assert_eq!(sample(&vertices, 25.0), Some(PickTarget::Sprite(0)));
        assert_eq!(sample(&vertices, 75.0), Some(PickTarget::Sprite(2)));
        for vertex in &mut vertices[12..] {
            vertex.color[3] = 0.0;
        }
        assert_eq!(sample(&vertices, 75.0), Some(PickTarget::Sprite(1)));
    }

    #[test]
    fn edited_sprite_layers_sort_back_to_front_in_both_projections() -> Result<()> {
        use crate::{
            SceneRenderer,
            editing::{EditCommand, EditSession},
        };
        use std::{path::Path, time::Duration};
        use zeph_rhi::{DrawTexture, TextureSlots};

        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let mut session = EditSession::load(&path)?;
        let id = "world-sprite-blend";
        let index = session.project().scene_index(Some(id))?;
        let read =
            |session: &EditSession| session.project().scenes[index].hybrid_sprites().unwrap()[0];
        let start = read(&session);
        let sprite = WorldSprite {
            position: [1.0, -0.44, 1.0],
            ..start
        };
        let command = |sprite| EditCommand::SetHybridSprite {
            scene: id.into(),
            index: 0,
            sprite,
        };
        assert!(
            session
                .execute(command(WorldSprite {
                    alpha_mode: SpriteAlphaMode::Opaque,
                    tint: white(),
                    ..start
                }))
                .is_err()
        );
        assert_eq!(read(&session), start);
        let mut renderer = SceneRenderer::new(session.project(), index)?;
        session.execute(command(sprite))?;
        let mut slots = TextureSlots::default();
        let handle = slots.insert(());
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let order = |renderer: &mut SceneRenderer, session: &EditSession| {
            renderer
                .frame(session.project(), extent, Duration::ZERO)?
                .with_frame(Some(handle), |frame| {
                    frame.validate()?;
                    let sprites_start = frame.vertices.len() - 3 * QUAD_VERTICES;
                    let mut order = Vec::new();
                    for draw in frame
                        .draws
                        .iter()
                        .filter(|draw| draw.alpha == AlphaMode::Blend)
                    {
                        assert_eq!(draw.texture, Some(DrawTexture::Sprite(handle)));
                        order.extend(
                            (draw.first_vertex..draw.first_vertex + draw.vertex_count)
                                .step_by(QUAD_VERTICES)
                                .map(|first| (first as usize - sprites_start) / QUAD_VERTICES),
                        );
                    }
                    Ok(order)
                })
        };
        for _ in 0..2 {
            let front = order(&mut renderer, &session)?;
            assert_eq!(front.len(), 3);
            assert!(front.iter().position(|&i| i == 1) < front.iter().position(|&i| i == 0));
            renderer.orbit(std::f32::consts::PI, 0.0);
            let reverse = order(&mut renderer, &session)?;
            assert!(reverse.iter().position(|&i| i == 0) < reverse.iter().position(|&i| i == 1));
            renderer.orbit(std::f32::consts::PI, 0.0);
            renderer.toggle_projection();
        }
        session.execute(EditCommand::Undo {})?;
        assert_eq!(read(&session), start);
        assert!(!session.is_dirty());
        Ok(())
    }
}
