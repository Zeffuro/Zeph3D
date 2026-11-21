use anyhow::{Result, ensure};
use glam::{DVec2, DVec3, Mat4, Quat, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use zeph_asset::{AssetId, Texture};
use zeph_rhi::{Extent, Vertex};
use zeph_scene::{DrawInstance, Visual};

use crate::geometry::{QUAD_VERTICES, quad};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Hybrid {
    pub mesh: AssetId,
    pub texture: AssetId,
    pub spin_radians_per_second: f32,
    pub sprites: Vec<Sprite>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sprite {
    pub position: [f32; 3],
    pub size: [f32; 2],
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
            ensure!(
                Vec3::from_array(sprite.position).abs().max_element() <= 100.0
                    && sprite.position.iter().all(|value| value.is_finite())
                    && sprite
                        .size
                        .iter()
                        .all(|value| (0.001..=100.0).contains(value)),
                "hybrid sprite position or size outside the supported range"
            );
        }
        Ok(())
    }
}

pub(super) fn validate_texture(texture: &Texture) -> Result<()> {
    let pixels = texture.transcode(false)?;
    ensure!(
        pixels
            .mips
            .iter()
            .all(|mip| mip.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255)),
        "pickable world sprites require an opaque texture"
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PickTarget {
    Mesh,
    Sprite(u32),
}

pub(super) fn append_sprites(
    scene: &Hybrid,
    instances: &[DrawInstance],
    clip: Mat4,
    rotation: Quat,
    selected: Option<PickTarget>,
    vertices: &mut Vec<Vertex>,
) {
    if selected == Some(PickTarget::Mesh) {
        for vertex in vertices.iter_mut() {
            vertex.color[0] = 0.9;
            vertex.color[1] *= 0.72;
        }
    }
    for instance in instances {
        let Visual::Sprite(index) = instance.visual else {
            continue;
        };
        let [width, height] = scene.sprites[index as usize].size;
        let transform = Mat4::from_scale_rotation_translation(
            Vec3::new(width * 0.5, height * 0.5, 1.0),
            rotation,
            instance.transform.w_axis.truncate(),
        );
        let start = vertices.len();
        quad(clip * transform, vertices);
        if selected == Some(PickTarget::Sprite(index)) {
            for vertex in &mut vertices[start..] {
                vertex.color = [1.0, 0.75, 0.33, 1.0];
            }
        }
    }
}

pub(super) fn pick(
    vertices: &[Vertex],
    mesh_vertices: usize,
    extent: Extent,
    cursor: [f64; 2],
) -> Option<PickTarget> {
    let bounds = DVec2::new(f64::from(extent.width), f64::from(extent.height));
    let point = DVec2::from_array(cursor);
    if !extent.has_area()
        || !point.is_finite()
        || point.cmplt(DVec2::ZERO).any()
        || point.cmpge(bounds).any()
    {
        return None;
    }
    let ndc = point / bounds * DVec2::new(2.0, -2.0) + DVec2::new(-1.0, 1.0);
    let mut best = 0.0;
    let mut selected = None;
    for (index, triangle) in vertices.as_chunks::<3>().0.iter().enumerate() {
        let Some(depth) = depth_at(
            triangle.map(|vertex| Vec4::from_array(vertex.clip_position)),
            ndc,
        ) else {
            continue;
        };
        let depth = depth as f32;
        if depth > best {
            best = depth;
            let first = index * 3;
            selected = Some(if first < mesh_vertices {
                PickTarget::Mesh
            } else {
                PickTarget::Sprite(((first - mesh_vertices) / QUAD_VERTICES) as u32)
            });
        }
    }
    selected
}

fn depth_at(triangle: [Vec4; 3], ndc: DVec2) -> Option<f64> {
    // Intersect in homogeneous clip space so triangles crossing the near plane still pick correctly.
    let [a, b, c] =
        triangle.map(|p| DVec2::new(f64::from(p.x), f64::from(p.y)) - ndc * f64::from(p.w));
    let weights = DVec3::new(b.perp_dot(c), c.perp_dot(a), a.perp_dot(b));
    let sum = weights.element_sum();
    if sum == 0.0 {
        return None;
    }
    let barycentric = weights / sum;
    if barycentric.min_element() < -1e-8 {
        return None;
    }
    let z = barycentric.dot(DVec3::from_array(triangle.map(|p| f64::from(p.z))));
    let w = barycentric.dot(DVec3::from_array(triangle.map(|p| f64::from(p.w))));
    (z > 0.0 && z <= w).then(|| z / w)
}

#[cfg(test)]
mod tests {
    use super::*;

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
            pick(&vertices[..9], 3, extent, [50.0; 2]),
            Some(PickTarget::Mesh)
        );
        assert_eq!(
            pick(&vertices, 3, extent, [50.0; 2]),
            Some(PickTarget::Sprite(1))
        );
        assert_eq!(pick(&vertices, 3, extent, [10.0, 0.0]), None);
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
            pick(&vertices, 0, extent, [390.0, 230.0]),
            Some(PickTarget::Sprite(0))
        );
    }
}
