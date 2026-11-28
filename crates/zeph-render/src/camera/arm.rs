use anyhow::Result;
use glam::{Mat3, Mat4, Quat, Vec3};
use zeph_physics::sphere_cast_box;

use crate::EntityScene;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ObstacleBox {
    center: Vec3,
    rotation: Quat,
    half_extents: Vec3,
}

impl ObstacleBox {
    pub(crate) fn at(half_extents: Vec3, (model, rotation): (Mat4, Quat)) -> Self {
        let basis = Mat3::from_quat(rotation).transpose() * Mat3::from_mat4(model);
        // Enclose a box even when a rotated child inherits nonuniform scale.
        let half_extents = basis.x_axis.abs() * half_extents.x
            + basis.y_axis.abs() * half_extents.y
            + basis.z_axis.abs() * half_extents.z;
        Self {
            center: model.w_axis.truncate(),
            rotation,
            half_extents,
        }
    }

    pub(crate) fn cast(self, origin: Vec3, delta: Vec3, radius: f32) -> Option<f32> {
        sphere_cast_box(
            origin,
            delta,
            radius,
            self.center,
            self.rotation,
            self.half_extents,
        )
    }
}

pub(crate) fn sweep_boxes(
    boxes: impl Iterator<Item = ObstacleBox>,
    origin: Vec3,
    delta: Vec3,
    radius: f32,
) -> Option<f32> {
    boxes
        .filter_map(|obstacle| obstacle.cast(origin, delta, radius))
        .min_by(f32::total_cmp)
}

pub(crate) struct SceneObstacles<'a> {
    scene: &'a EntityScene,
    marked: Vec<(usize, Vec3)>,
    order: Vec<usize>,
    parents: Vec<Option<usize>>,
}

impl<'a> SceneObstacles<'a> {
    pub(crate) fn new(scene: &'a EntityScene) -> Result<Self> {
        let marked: Vec<_> = scene
            .entities
            .iter()
            .enumerate()
            .filter_map(|(index, entity)| Some((index, entity.components.camera_obstacle()?)))
            .collect();
        let (order, parents) = if marked.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            scene.layout()?
        };
        Ok(Self {
            scene,
            marked,
            order,
            parents,
        })
    }

    pub(crate) fn marked(&self) -> impl Iterator<Item = (&str, Vec3)> {
        self.marked
            .iter()
            .map(|&(index, half)| (self.scene.entities[index].id.as_str(), half))
    }

    pub(crate) fn blockers(&self, follow: Option<&str>, mount: Option<&str>) -> Vec<usize> {
        if self.marked.is_empty() {
            return Vec::new();
        }
        let entity_index = |id| {
            self.scene
                .entities
                .iter()
                .position(|entity| Some(entity.id.as_str()) == id)
        };
        let follow = entity_index(follow);
        let mount = entity_index(mount);
        self.marked
            .iter()
            .enumerate()
            .filter_map(|(slot, &(index, _))| {
                let included = std::iter::successors(Some(index), |&node| self.parents[node])
                    .all(|node| Some(node) != follow && Some(node) != mount);
                included.then_some(slot)
            })
            .collect()
    }

    pub(crate) fn authored_boxes(&self) -> Vec<ObstacleBox> {
        if self.marked.is_empty() {
            return Vec::new();
        }
        let mut world = vec![(Mat4::IDENTITY, Quat::IDENTITY); self.scene.entities.len()];
        for &index in &self.order {
            let local = self.scene.entities[index].transform.local();
            let local_matrix = Mat4::from_scale_rotation_translation(
                local.scale,
                local.rotation,
                local.translation,
            );
            world[index] = if let Some(parent) = self.parents[index] {
                let (matrix, rotation) = world[parent];
                (
                    matrix * local_matrix,
                    (rotation * local.rotation).normalize(),
                )
            } else {
                (local_matrix, local.rotation)
            };
        }
        self.marked
            .iter()
            .map(|&(index, half)| ObstacleBox::at(half, world[index]))
            .collect()
    }
}
