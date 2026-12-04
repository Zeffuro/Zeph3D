use std::ops::Range;

use anyhow::{Context, Result};
use glam::{Mat3, Mat4, Vec3};
use zeph_rhi::VisibilityMesh;

use super::{Basis, skin::VertexUpdates};

pub(super) struct RigidPlacement {
    vertices: Range<usize>,
    inverse_rest: Mat3,
    rest: RigidPose,
    pub(super) pose: RigidPose,
}

#[derive(Clone, Copy)]
pub(super) struct RigidPose {
    linear: Mat3,
    center: Vec3,
    half: f32,
}

impl RigidPose {
    pub(super) fn bounds(self, model: Mat4) -> [f32; 4] {
        (self.center + model.w_axis.truncate())
            .extend(self.half)
            .to_array()
    }
}

impl RigidPlacement {
    pub(super) fn new(vertices: Range<usize>, linear: Mat3, center: Vec3, half: f32) -> Self {
        let rest = RigidPose {
            linear,
            center,
            half,
        };
        Self {
            vertices,
            inverse_rest: linear.inverse(),
            rest,
            pose: rest,
        }
    }

    pub(super) fn stage(
        &self,
        mesh: &VisibilityMesh,
        rest_mesh: &VisibilityMesh,
        updates: &mut VertexUpdates,
        model: Mat4,
    ) -> Result<Option<RigidPose>> {
        let linear = Mat3::from_mat4(model);
        if linear == self.pose.linear {
            return Ok(None);
        }
        if linear == self.rest.linear {
            updates.restore_rigid(mesh, rest_mesh, self.vertices.clone())?;
            return Ok(Some(self.rest));
        }
        let basis = Basis::new(linear * self.inverse_rest)?;
        let mut read = rest_mesh
            .material_vertex_reader()
            .context("missing indexed rigid rest vertices")?;
        let vertices = self.vertices.clone().map(|index| {
            let mut vertex = *read(index);
            let point = Vec3::from_array(vertex.position) * self.rest.half + self.rest.center;
            vertex.position = (basis.linear * point).to_array();
            let [x, y, z, roughness] = vertex.normal_roughness;
            vertex.normal_roughness = (basis.normals * Vec3::new(x, y, z))
                .normalize_or_zero()
                .extend(roughness)
                .to_array();
            let [x, y, z, hand] = vertex.tangent;
            vertex.tangent = (basis.linear * Vec3::new(x, y, z))
                .normalize_or_zero()
                .extend(hand)
                .to_array();
            vertex
        });
        let (center, half) = updates.append_rigid(mesh, self.vertices.clone(), vertices)?;
        Ok(Some(RigidPose {
            linear,
            center,
            half,
        }))
    }
}
