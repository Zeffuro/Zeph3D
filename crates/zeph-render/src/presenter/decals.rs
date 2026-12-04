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

use super::{SurfaceKind, SurfaceRange, authored_indexed::AuthoredIndexed};

mod atlas;
mod indexed;
mod material;
mod skin;
mod tiles;
pub(in crate::presenter) use indexed::IndexedReceiver;
use indexed::{IndexedReceivers, ReceiverView};
pub(super) use material::MaterialDecalScene;
use skin::IndexedSkins;
pub(in crate::presenter) use skin::StreamedSkins;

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
type ProjectReceiver<'a> = dyn FnMut([Vec3; 3], f32, bool) -> bool + 'a;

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

#[derive(Clone, Copy, PartialEq)]
struct ProjectedTriangle {
    vertices: [ProjectedVertex; 3],
    front_only: bool,
}

#[derive(Default, PartialEq)]
struct ProjectedGeometry {
    triangles: Vec<ProjectedTriangle>,
    overflow: bool,
}

impl ProjectedGeometry {
    fn clear(&mut self) {
        self.triangles.clear();
        self.overflow = false;
    }

    fn clip(
        &mut self,
        projector: &Projector,
        points: [Vec3; 3],
        winding: f32,
        front_only: bool,
    ) -> bool {
        if !self.overflow {
            projector.clip(points, winding, |vertices| {
                if self.triangles.len() == DECAL_VERTEX_RESERVE / 3 {
                    self.overflow = true;
                } else {
                    self.triangles.push(ProjectedTriangle {
                        vertices,
                        front_only,
                    });
                }
            });
            if self.overflow {
                self.triangles.clear();
            }
        }
        !self.overflow
    }
}

pub(super) struct DecalScene {
    settings: Vec<(EntityId, f32)>,
    textures: Vec<AssetId>,
    poses: Vec<Option<Mat4>>,
    prior_poses: Vec<Option<Mat4>>,
    receivers: Vec<DrawInstance>,
    prior_receivers: Vec<DrawInstance>,
    indexed_receivers: Option<IndexedReceivers>,
    indexed_skins: IndexedSkins,
    pub(super) streamed_skins: StreamedSkins,
    base_geometry: Vec<ProjectedGeometry>,
    triangles: Vec<ProjectedTriangle>,
    ranges: Vec<(usize, Range<usize>, Vec3)>,
    skipped_budget: usize,
    #[cfg(test)]
    rebuilds: usize,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct DecalReport {
    pub projectors: usize,
    pub triangles: usize,
    pub skipped_budget: usize,
    pub material_projectors: usize,
    pub material_mip_limit: Option<u32>,
}

impl super::SceneRenderer {
    pub fn decal_report(&self) -> Option<DecalReport> {
        let decals = self.decals.as_deref();
        let material = self.material_decals.as_deref();
        (decals.is_some() || material.is_some()).then(|| DecalReport {
            projectors: decals.map_or(0, |decals| decals.settings.len())
                + material.map_or(0, MaterialDecalScene::projectors),
            triangles: decals.map_or(0, |decals| decals.triangles.len()),
            skipped_budget: decals.map_or(0, |decals| decals.skipped_budget)
                + material.map_or(0, |scene| scene.skipped),
            material_projectors: material.map_or(0, MaterialDecalScene::projectors),
            material_mip_limit: material.map(|scene| scene.atlas.mip_limit),
        })
    }
}

impl DecalScene {
    pub(super) fn new(
        scene: &EntityScene,
        geometry: &AuthoredGeometry,
        hidden: &HashSet<&str>,
        hdr_material_decals: bool,
    ) -> Option<Self> {
        let projectors = scene.entities.iter().filter_map(|entity| {
            let decal = entity.components.projected_decal()?;
            if !decal.enabled
                || decal.opacity == 0.0
                || hidden.contains(entity.id.as_str())
                || (hdr_material_decals && decal.affect_material)
            {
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
            indexed_receivers: None,
            indexed_skins: IndexedSkins::default(),
            streamed_skins: StreamedSkins::default(),
            base_geometry: Vec::new(),
            triangles: Vec::new(),
            ranges: Vec::new(),
            skipped_budget: 0,
            #[cfg(test)]
            rebuilds: 0,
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

    pub(super) fn begin_skin_frame(&mut self, runtime: &Runtime) {
        self.collect_poses(runtime);
        self.streamed_skins.begin(&self.poses);
    }

    pub(super) fn update(
        &mut self,
        project: &Project,
        terrain: Option<&TerrainMesh>,
        materials: &[SurfaceMaterial],
    ) {
        let skin_changed = self.streamed_skins.finish();
        let base_changed = self.poses != self.prior_poses || self.receivers != self.prior_receivers;
        if base_changed {
            let receivers = std::mem::take(&mut self.receivers);
            self.reclip_base(terrain, None, |_, emit| {
                for receiver in &receivers {
                    receiver_triangles(receiver, project, materials, |triangle, winding| {
                        emit(triangle, winding, false);
                    });
                }
            });
            self.receivers = std::mem::replace(&mut self.prior_receivers, receivers);
        }
        if base_changed || skin_changed {
            self.compose();
        }
        self.receivers.clear();
    }

    pub(super) fn update_indexed(
        &mut self,
        runtime: &Runtime,
        indexed: &AuthoredIndexed,
        terrain: Option<&TerrainMesh>,
        eye: [f32; 4],
    ) {
        self.collect_poses(runtime);
        let instances = indexed.decal_instances();
        let rigid_revision = indexed.decal_rigid_revision();
        let streamed_skin_changed = self.streamed_skins.finish();
        let indexed_skin_changed = self.indexed_skins.update(indexed, &self.poses, eye);
        let filtered_eye = (eye[3] != 0.0 && instances.has_camera_distances()).then_some(eye);
        let same_poses = self.poses == self.prior_poses;
        if same_poses
            && self.indexed_receivers.as_ref().is_some_and(|prior| {
                prior.eye == filtered_eye
                    && prior.rigid_revision == rigid_revision
                    && prior.wind_rest_revision == indexed.decal_wind_rest_revision()
                    && prior.instances.same_snapshot(instances)
            })
        {
            if streamed_skin_changed || indexed_skin_changed {
                self.compose();
            }
            return;
        }
        let geometry_changed = self
            .indexed_receivers
            .as_ref()
            .is_none_or(|prior| prior.rigid_revision != rigid_revision);
        let current = ReceiverView {
            instances,
            eye: filtered_eye.as_ref(),
        };
        let mut receivers = self
            .indexed_receivers
            .take()
            .unwrap_or_else(|| IndexedReceivers::new(current, filtered_eye, self.poses.len()));
        let rigid_changed = receivers.match_projectors(
            indexed,
            &self.prior_poses,
            &self.poses,
            current,
            geometry_changed,
        );
        if rigid_changed {
            self.reclip_base(terrain, Some(&receivers.dirty), |projector, emit| {
                indexed.visit_decal_triangles(
                    receivers.projectors[projector]
                        .in_order()
                        .filter(|receiver| current.visible(receiver)),
                    instances,
                    |triangle, front_only| emit(triangle, 1.0, front_only),
                );
            });
        }
        if rigid_changed || streamed_skin_changed || indexed_skin_changed {
            self.compose();
        }
        receivers.rigid_revision = rigid_revision;
        receivers.instances = instances.clone();
        receivers.eye = filtered_eye;
        self.indexed_receivers = Some(receivers);
    }

    fn collect_poses(&mut self, runtime: &Runtime) {
        self.poses.clear();
        self.poses.extend(
            self.settings
                .iter()
                .map(|(id, _)| runtime.extracted_transform(*id)),
        );
    }

    fn reclip_base(
        &mut self,
        terrain: Option<&TerrainMesh>,
        dirty: Option<&[bool]>,
        mut visit: impl FnMut(usize, &mut ProjectReceiver<'_>),
    ) {
        zeph_profile::scope!("Project decal geometry");
        self.base_geometry
            .resize_with(self.poses.len(), ProjectedGeometry::default);
        for (index, (&pose, geometry)) in self.poses.iter().zip(&mut self.base_geometry).enumerate()
        {
            if dirty.is_some_and(|dirty| !dirty[index]) {
                continue;
            }
            geometry.clear();
            let Some(projector) = pose.and_then(Projector::new) else {
                continue;
            };
            if let Some(terrain) = terrain {
                for triangle in terrain.world_triangles() {
                    if !geometry.clip(&projector, triangle, 1.0, false) {
                        break;
                    }
                }
            }
            if !geometry.overflow {
                visit(index, &mut |triangle, winding, front_only| {
                    geometry.clip(&projector, triangle, winding, front_only)
                });
            }
        }
    }

    fn compose(&mut self) {
        #[cfg(test)]
        {
            self.rebuilds += 1;
        }
        self.triangles.clear();
        self.ranges.clear();
        self.skipped_budget = 0;
        for (index, pose) in self.poses.iter().enumerate() {
            let Some(pose) = pose else {
                continue;
            };
            let start = self.triangles.len();
            let mut overflow = false;
            for geometry in [
                self.base_geometry.get(index),
                self.streamed_skins.triangles(index),
                self.indexed_skins.triangles(index),
            ]
            .into_iter()
            .flatten()
            {
                if geometry.overflow
                    || self.triangles.len() + geometry.triangles.len() > DECAL_VERTEX_RESERVE / 3
                {
                    overflow = true;
                    break;
                }
                self.triangles.extend_from_slice(&geometry.triangles);
            }
            if overflow {
                self.triangles.truncate(start);
                self.skipped_budget += 1;
            } else if start != self.triangles.len() {
                self.ranges
                    .push((index, start..self.triangles.len(), pose.w_axis.truncate()));
            }
        }
        std::mem::swap(&mut self.poses, &mut self.prior_poses);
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
            let visible = self.triangles[range.clone()].iter().filter(|triangle| {
                !triangle.front_only
                    || view.front_face(triangle.vertices.map(|vertex| vertex.position))
            });
            vertices.extend(
                visible
                    .flat_map(|triangle| triangle.vertices)
                    .map(|vertex| {
                        let mut clip = view.clip * vertex.position.extend(1.0);
                        // Offset a few depth ULPs so coplanar receiver fragments pass reverse-Z.
                        clip.z += clip.z.abs() * (f32::EPSILON * 16.0);
                        Vertex {
                            clip_position: clip.to_array(),
                            color: [1.0, 1.0, 1.0, opacity],
                            uv: vertex.uv,
                            ..Vertex::default()
                        }
                    }),
            );
            if vertices.len() as u32 == start {
                continue;
            }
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

    fn bounds(&self) -> (Vec3, Vec3) {
        (
            self.world.w_axis.truncate(),
            (self.world.x_axis.abs() + self.world.y_axis.abs() + self.world.z_axis.abs())
                .truncate(),
        )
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
mod tests;
