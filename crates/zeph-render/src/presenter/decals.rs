use std::{collections::HashSet, ops::Range};

use glam::{Mat4, Vec3};
use serde::Serialize;
use zeph_asset::{AssetId, ImportedAlphaMode};
use zeph_rhi::{AlphaMode, Vertex};
use zeph_scene::{DrawInstance, EntityId, Runtime, Visual};

use crate::{
    EntityScene, Project, ViewStyle,
    geometry::{CUBE_CORNERS, CUBE_FACES, QUAD_INDICES},
    material_library::SurfaceMaterial,
    materials::{View, mesh_normalization},
    picking::AuthoredGeometry,
    terrain::TerrainMesh,
};

use super::{SurfaceKind, SurfaceRange};

pub(crate) const MAX_PROJECTORS: usize = 12;
pub(crate) const DECAL_VERTEX_RESERVE: usize = 768;
const SIDES: [(usize, f32); 6] = [
    (0, 1.0),
    (0, -1.0),
    (1, 1.0),
    (1, -1.0),
    (2, 1.0),
    (2, -1.0),
];
const MAX_POLYGON: usize = SIDES.len() + 3;

struct Projector {
    world: Mat4,
    local: Mat4,
    direction: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ProjectedVertex {
    position: Vec3,
    uv: [f32; 2],
}

pub(super) struct DecalScene {
    settings: Vec<(EntityId, f32)>,
    textures: Vec<AssetId>,
    poses: Vec<Option<Mat4>>,
    prior_poses: Vec<Option<Mat4>>,
    receivers: Vec<DrawInstance>,
    prior_receivers: Vec<DrawInstance>,
    vertices: Vec<ProjectedVertex>,
    ranges: Vec<(usize, Range<usize>, Vec3)>,
    skipped_budget: usize,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct DecalReport {
    pub projectors: usize,
    pub triangles: usize,
    pub skipped_budget: usize,
}

impl super::SceneRenderer {
    pub fn decal_report(&self) -> Option<DecalReport> {
        let decals = self.decals.as_deref()?;
        Some(DecalReport {
            projectors: decals.settings.len(),
            triangles: decals.vertices.len() / 3,
            skipped_budget: decals.skipped_budget,
        })
    }
}

impl DecalScene {
    pub(super) fn new(
        scene: &EntityScene,
        geometry: &AuthoredGeometry,
        hidden: &HashSet<&str>,
    ) -> Option<Self> {
        let projectors = scene.entities.iter().filter_map(|entity| {
            let decal = entity.components.projected_decal()?;
            if !decal.enabled || decal.opacity == 0.0 || hidden.contains(entity.id.as_str()) {
                return None;
            }
            let texture = decal.texture.as_ref()?;
            let id = geometry
                .entities()
                .find_map(|(id, name)| (name == entity.id).then_some(id))?;
            Some(((id, decal.opacity), texture.clone()))
        });
        let (settings, textures): (Vec<_>, Vec<_>) = projectors.unzip();
        (!settings.is_empty()).then_some(Self {
            settings,
            textures,
            poses: Vec::new(),
            prior_poses: Vec::new(),
            receivers: Vec::new(),
            prior_receivers: Vec::new(),
            vertices: Vec::new(),
            ranges: Vec::new(),
            skipped_budget: 0,
        })
    }

    pub(super) fn textures(&self) -> &[AssetId] {
        &self.textures
    }

    pub(super) fn record(&mut self, receiver: DrawInstance) {
        if matches!(
            receiver.visual,
            Visual::Cube | Visual::Mesh(_) | Visual::MaterialMesh { .. }
        ) {
            self.receivers.push(receiver);
        }
    }

    pub(super) fn update(
        &mut self,
        runtime: &Runtime,
        project: &Project,
        terrain: Option<&TerrainMesh>,
        materials: &[SurfaceMaterial],
    ) {
        self.poses.clear();
        self.poses.extend(
            self.settings
                .iter()
                .map(|(id, _)| runtime.extracted_transform(*id)),
        );
        if self.poses != self.prior_poses || self.receivers != self.prior_receivers {
            zeph_profile::scope!("Project decal geometry");
            self.vertices.clear();
            self.ranges.clear();
            self.skipped_budget = 0;
            for (index, pose) in self.poses.iter().enumerate() {
                let Some(projector) = pose.and_then(Projector::new) else {
                    continue;
                };
                let start = self.vertices.len();
                let mut overflow = false;
                let mut accept = |triangle| {
                    if self.vertices.len() + 3 <= DECAL_VERTEX_RESERVE {
                        self.vertices.extend(triangle);
                    } else {
                        overflow = true;
                    }
                };
                if let Some(terrain) = terrain {
                    for triangle in terrain.world_triangles() {
                        projector.clip(triangle, 1.0, &mut accept);
                    }
                }
                for receiver in &self.receivers {
                    receiver_triangles(receiver, project, materials, |triangle, winding| {
                        projector.clip(triangle, winding, &mut accept);
                    });
                }
                if overflow {
                    self.vertices.truncate(start);
                    self.skipped_budget += 1;
                } else if start != self.vertices.len() {
                    self.ranges.push((
                        index,
                        start..self.vertices.len(),
                        projector.world.w_axis.truncate(),
                    ));
                }
            }
            std::mem::swap(&mut self.poses, &mut self.prior_poses);
            std::mem::swap(&mut self.receivers, &mut self.prior_receivers);
        }
        self.receivers.clear();
    }

    pub(super) fn append(
        &self,
        view: View,
        hdr: bool,
        (vertices, ranges, blend_order): (
            &mut Vec<Vertex>,
            &mut Vec<SurfaceRange>,
            &mut Vec<(usize, f32)>,
        ),
    ) {
        if view.style != ViewStyle::Standard {
            return;
        }
        for (index, range, center) in &self.ranges {
            let start = vertices.len() as u32;
            let opacity = self.settings[*index].1;
            vertices.extend(self.vertices[range.clone()].iter().map(|vertex| {
                let mut clip = view.clip * vertex.position.extend(1.0);
                // Offset a few depth ULPs so coplanar receiver fragments pass reverse-Z.
                clip.z += clip.z.abs() * (f32::EPSILON * 16.0);
                Vertex {
                    clip_position: clip.to_array(),
                    color: [1.0, 1.0, 1.0, opacity],
                    uv: vertex.uv,
                    ..Vertex::default()
                }
            }));
            let depth = if hdr {
                view.view_depth.dot(center.extend(1.0))
            } else {
                view.blend_depth(*center)
            };
            blend_order.push((ranges.len(), depth));
            ranges.push(SurfaceRange {
                start,
                end: vertices.len() as u32,
                kind: SurfaceKind::Decal(*index),
                separate_uvs: false,
                indexed_solid: false,
            });
        }
    }
}

fn receiver_triangles(
    receiver: &DrawInstance,
    project: &Project,
    materials: &[SurfaceMaterial],
    mut emit: impl FnMut([Vec3; 3], f32),
) {
    let pose = receiver.transform;
    let winding = pose.determinant().signum();
    let (index, material) = match receiver.visual {
        Visual::Cube => {
            let vertices = CUBE_CORNERS.map(|point| pose.transform_point3(Vec3::from(point)));
            for face in CUBE_FACES {
                for triangle in QUAD_INDICES.as_chunks::<3>().0 {
                    emit(triangle.map(|index| vertices[face[index]]), winding);
                }
            }
            return;
        }
        Visual::Mesh(index) => (index, None),
        Visual::MaterialMesh { mesh, material } => (mesh, Some(material)),
        _ => return,
    };
    if material.is_some_and(|id| materials[id as usize].definition.alpha_mode != AlphaMode::Opaque)
    {
        return;
    }
    let mesh = &project.meshes[index as usize];
    let (center, scale) = mesh_normalization(mesh);
    for (index, primitive) in mesh.primitives().iter().enumerate() {
        if material.is_none()
            && let Some(data) = mesh.imported_materials()
            && let Some(slot) = data.primitive_materials[index]
            && data.materials[slot as usize].alpha_mode != ImportedAlphaMode::Opaque
        {
            continue;
        }
        for triangle in primitive.indices.as_chunks::<3>().0 {
            emit(
                triangle.map(|index| {
                    let point = Vec3::from(primitive.vertices[index as usize].position);
                    pose.transform_point3((point - center) * scale)
                }),
                winding,
            );
        }
    }
}

impl Projector {
    fn new(world: Mat4) -> Option<Self> {
        let local = world.inverse();
        let direction = world.z_axis.truncate().normalize_or_zero();
        (local.is_finite() && direction != Vec3::ZERO).then_some(Self {
            world,
            local,
            direction,
        })
    }

    fn clip(
        &self,
        points: [Vec3; 3],
        front_winding: f32,
        mut emit: impl FnMut([ProjectedVertex; 3]),
    ) {
        let [a, b, c] = points;
        let face = ((b - a).cross(c - a) * front_winding).normalize_or_zero();
        if face.dot(self.direction) < 0.1 {
            return;
        }
        let mut polygon = [Vec3::ZERO; MAX_POLYGON];
        let mut scratch = [Vec3::ZERO; MAX_POLYGON];
        let local = points.map(|point| self.local.transform_point3(point));
        if local.iter().any(|point| !point.is_finite())
            || (0..3).any(|axis| {
                local.iter().all(|point| point[axis] < -1.0)
                    || local.iter().all(|point| point[axis] > 1.0)
            })
        {
            return;
        }
        polygon[..3].copy_from_slice(&local);
        let mut length = 3;
        for (axis, sign) in SIDES {
            length = clip_plane(&polygon[..length], &mut scratch, axis, sign);
            if length < 3 {
                return;
            }
            std::mem::swap(&mut polygon, &mut scratch);
        }
        let first = polygon[0];
        for pair in polygon[1..length].windows(2) {
            let a = pair[0] - first;
            let b = pair[1] - first;
            if (a.x * b.y - a.y * b.x).abs() <= 1e-8 {
                continue;
            }
            emit([first, pair[0], pair[1]].map(|point| ProjectedVertex {
                position: self.world.transform_point3(point),
                uv: [
                    (point.x * 0.5 + 0.5).clamp(0.0, 1.0),
                    (0.5 - point.y * 0.5).clamp(0.0, 1.0),
                ],
            }));
        }
    }
}

fn clip_plane(polygon: &[Vec3], output: &mut [Vec3; MAX_POLYGON], axis: usize, sign: f32) -> usize {
    let mut previous = polygon[polygon.len() - 1];
    let mut from = 1.0 - sign * previous[axis];
    let mut written = 0;
    for &point in polygon {
        let to = 1.0 - sign * point[axis];
        if (from < 0.0 && to > 0.0) || (from > 0.0 && to < 0.0) {
            let mut intersection = previous.lerp(point, from / (from - to));
            intersection[axis] = sign;
            output[written] = intersection;
            written += 1;
        }
        if to >= 0.0 {
            output[written] = point;
            written += 1;
        }
        previous = point;
        from = to;
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_clips_on_the_receiver_plane_and_rejects_backfaces() {
        let pose = Mat4::from_scale_rotation_translation(
            Vec3::new(1.5, 0.75, 0.4),
            glam::Quat::from_rotation_x(0.75),
            Vec3::new(2.0, 1.0, -3.0),
        );
        let projector = Projector::new(pose).unwrap();
        let world =
            |local: [[f32; 3]; 3]| local.map(|point| pose.transform_point3(Vec3::from(point)));
        let points = world([[-2.0, -1.0, -1.5], [2.0, -1.0, 1.5], [0.0, 2.0, 0.0]]);
        let mut triangles = Vec::new();
        projector.clip(points, 1.0, |face| triangles.push(face));
        assert!(triangles.len() >= 2);
        for vertex in triangles.iter().flatten() {
            let local = projector.local.transform_point3(vertex.position);
            assert!(local.abs().max_element() <= 1.00001);
            assert!((local.z - 0.75 * local.x).abs() < 1e-5);
            let [u, v] = vertex.uv;
            assert!((u - (0.5 + 0.5 * local.x)).abs() < 1e-5);
            assert!((v - (0.5 - 0.5 * local.y)).abs() < 1e-5);
        }
        let [a, b, c] = points;
        projector.clip([a, c, b], 1.0, |_| panic!("backface projected"));
        projector.clip(
            world([[-1.0, -1.0, -2.0], [1.0, -1.0, -2.0], [0.0, 1.0, -2.0]]),
            1.0,
            |_| panic!("receiver beyond the projection depth"),
        );
    }
}
