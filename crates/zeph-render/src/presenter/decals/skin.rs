use glam::{Mat3, Mat4, Vec3};
use zeph_asset::{MeshSidedness, MeshVertex};

use super::{ProjectedGeometry, Projector};
use crate::{
    materials::IndexedSurface,
    presenter::authored_indexed::{AuthoredIndexed, IndexedSkinReceiver},
};

#[derive(Default)]
pub(in crate::presenter) struct StreamedSkins {
    collecting: bool,
    poses: Vec<Option<Mat4>>,
    projectors: Vec<Option<Projector>>,
    current: Vec<ProjectedGeometry>,
    previous: Vec<ProjectedGeometry>,
}

impl StreamedSkins {
    pub(super) fn begin(&mut self, poses: &[Option<Mat4>]) {
        self.collecting = true;
        if self.poses != poses {
            self.poses.clear();
            self.poses.extend_from_slice(poses);
            self.projectors.clear();
            self.projectors
                .extend(poses.iter().map(|pose| pose.and_then(Projector::new)));
        }
        self.current
            .resize_with(poses.len(), ProjectedGeometry::default);
        for geometry in &mut self.current {
            geometry.clear();
        }
    }

    pub(super) fn finish(&mut self) -> bool {
        if !std::mem::take(&mut self.collecting) {
            return false;
        }
        let changed = self.current != self.previous;
        std::mem::swap(&mut self.current, &mut self.previous);
        changed
    }

    pub(super) fn triangles(&self, index: usize) -> Option<&ProjectedGeometry> {
        self.previous.get(index)
    }

    pub(in crate::presenter) fn record<'a>(
        &mut self,
        model: Mat4,
        vertices: &[MeshVertex],
        opaque_surfaces: impl Iterator<Item = IndexedSurface<'a>> + Clone,
    ) {
        if vertices.is_empty()
            || !self
                .projectors
                .iter()
                .zip(&self.current)
                .any(|(projector, geometry)| projector.is_some() && !geometry.overflow)
        {
            return;
        }
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for vertex in vertices {
            let point = Vec3::from_array(vertex.position);
            min = min.min(point);
            max = max.max(point);
        }
        let linear = Mat3::from_mat4(model);
        let half = (max - min) * 0.5;
        let center = model.transform_point3(min + half);
        let extent = linear.x_axis.abs() * half.x
            + linear.y_axis.abs() * half.y
            + linear.z_axis.abs() * half.z;
        let mirrored = linear.determinant().is_sign_negative();
        for (projector, geometry) in self.projectors.iter().zip(&mut self.current) {
            let Some(projector) = projector.as_ref().filter(|_| !geometry.overflow) else {
                continue;
            };
            let (origin, projector_extent) = projector.bounds();
            if !(center - origin)
                .abs()
                .cmple(extent + projector_extent)
                .all()
            {
                continue;
            }
            'surfaces: for surface in opaque_surfaces.clone() {
                let front_only = surface.sidedness == MeshSidedness::Front;
                for indices in surface.indices.as_chunks::<3>().0 {
                    let mut points = indices.map(|i| {
                        model.transform_point3(Vec3::from_array(
                            surface.vertices[i as usize].position,
                        ))
                    });
                    if mirrored
                        ^ (surface.sidedness != MeshSidedness::Legacy
                            && surface.face_reflected(indices))
                    {
                        points.swap(1, 2);
                    }
                    if !geometry.clip(projector, points, 1.0, front_only) {
                        break 'surfaces;
                    }
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct IndexedSkins {
    projectors: Vec<IndexedSkinProjector>,
    scratch: Vec<IndexedSkinReceiver>,
}

#[derive(Default)]
struct IndexedSkinProjector {
    pose: Option<Mat4>,
    projector: Option<Projector>,
    receivers: Vec<IndexedSkinReceiver>,
    geometry: ProjectedGeometry,
}

impl IndexedSkins {
    pub(super) fn update(
        &mut self,
        indexed: &AuthoredIndexed,
        poses: &[Option<Mat4>],
        eye: [f32; 4],
    ) -> bool {
        zeph_profile::scope!("Match indexed skin decal receivers");
        self.projectors
            .resize_with(poses.len(), IndexedSkinProjector::default);
        let mut changed = false;
        for (&pose, state) in poses.iter().zip(&mut self.projectors) {
            let moved = state.pose != pose;
            if moved {
                state.pose = pose;
                state.projector = pose.and_then(Projector::new);
            }
            self.scratch.clear();
            if let Some(projector) = &state.projector {
                let (center, extent) = projector.bounds();
                indexed.collect_skin_decal_receivers(center, extent, eye, &mut self.scratch);
            }
            if moved || state.receivers != self.scratch {
                zeph_profile::scope!("Project indexed skin decals");
                state.geometry.clear();
                if let Some(projector) = &state.projector {
                    indexed.visit_skin_decal_triangles(&self.scratch, |points, front_only| {
                        state.geometry.clip(projector, points, 1.0, front_only)
                    });
                }
                changed = true;
            }
            std::mem::swap(&mut self.scratch, &mut state.receivers);
        }
        changed
    }

    pub(super) fn triangles(&self, index: usize) -> Option<&ProjectedGeometry> {
        self.projectors.get(index).map(|state| &state.geometry)
    }
}
