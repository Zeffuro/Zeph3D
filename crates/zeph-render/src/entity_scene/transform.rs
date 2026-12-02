use anyhow::{Context, Result, ensure};
use glam::{DMat3, DQuat, DVec3, Mat3, Mat4, Quat, Vec3};

use super::{EntityScene, EntityTransform, world_matrix};

const BASIS_TOLERANCE: f64 = 2.0e-5;

impl EntityTransform {
    pub fn with_local_linear(mut self, linear: DMat3) -> Result<Self> {
        const ROUNDING: f64 = 5.0e-7;

        let lengths = DVec3::new(
            linear.x_axis.length(),
            linear.y_axis.length(),
            linear.z_axis.length(),
        );
        ensure!(
            lengths.is_finite() && lengths.min_element() > 0.0,
            "Result has a singular local transform"
        );
        let scale = lengths * DVec3::from_array(self.scale.map(|value| f64::from(value.signum())));
        let rotation = linear * DMat3::from_diagonal(scale.recip());
        ensure!(
            rotation.determinant() > 0.0
                && rotation.x_axis.dot(rotation.y_axis).abs() <= BASIS_TOLERANCE
                && rotation.x_axis.dot(rotation.z_axis).abs() <= BASIS_TOLERANCE
                && rotation.y_axis.dot(rotation.z_axis).abs() <= BASIS_TOLERANCE,
            "Operation would require local shear or a change in scale signs"
        );
        if !rotation.abs_diff_eq(authored_rotation(self), ROUNDING) {
            self.rotation_degrees = authored_xyz_angles(rotation);
        }
        let authored = authored_rotation(self);
        self.scale = std::array::from_fn(|index| {
            let axis = authored.col(index);
            let candidate = linear.col(index).dot(axis) / axis.length_squared();
            let previous = f64::from(self.scale[index]);
            if (previous - candidate).abs() <= candidate.abs() * ROUNDING {
                self.scale[index]
            } else {
                candidate as f32
            }
        });
        let rebuilt = authored * DMat3::from_diagonal(Vec3::from_array(self.scale).as_dvec3());
        ensure!(
            (0..3).all(|axis| rebuilt.col(axis).distance(linear.col(axis))
                <= lengths[axis] * BASIS_TOLERANCE),
            "Result cannot be represented by the authored rotation and scale"
        );
        Ok(self)
    }
}

fn authored_xyz_angles(basis: DMat3) -> [f32; 3] {
    let rotation = DMat3::from_quat(DQuat::from_mat3(&basis).normalize());
    let cosine_y = rotation.x_axis.x.hypot(rotation.y_axis.x);
    let y = rotation.z_axis.x.atan2(cosine_y);
    // The outer angles can be recovered until their matrix terms vanish.
    let (x, z) = if cosine_y > 1.0e-8 {
        (
            (-rotation.z_axis.y).atan2(rotation.z_axis.z),
            (-rotation.y_axis.x).atan2(rotation.x_axis.x),
        )
    } else {
        (rotation.y_axis.z.atan2(rotation.y_axis.y), 0.0)
    };
    [x, y, z].map(|radians| radians.to_degrees() as f32)
}

fn authored_rotation(transform: EntityTransform) -> DMat3 {
    Mat3::from_quat(transform.local().rotation).as_dmat3()
}

impl EntityScene {
    pub(crate) fn authored_world_poses(
        &self,
        order: &[usize],
        parents: &[Option<usize>],
    ) -> Vec<(Mat4, Quat)> {
        let mut world = vec![(Mat4::IDENTITY, Quat::IDENTITY); self.entities.len()];
        for &index in order {
            let local = self.entities[index].transform.local();
            let local_matrix = Mat4::from_scale_rotation_translation(
                local.scale,
                local.rotation,
                local.translation,
            );
            world[index] = if let Some(parent) = parents[index] {
                let (matrix, rotation) = world[parent];
                (
                    matrix * local_matrix,
                    (rotation * local.rotation).normalize(),
                )
            } else {
                (local_matrix, local.rotation)
            };
        }
        world
    }

    pub(crate) fn validate_transformed_entity(&self, index: usize) -> Result<()> {
        if self.character.is_some()
            || self.navigation.is_some()
            || self.duel.is_some()
            || self.entities[index].components.collider_2d().is_some()
            || self.entities[index]
                .components
                .character_motor_3d()
                .is_some()
            || self.entities[index].components.has_box_collider_3d()
            || self.entities[index].components.box_trigger_3d().is_some()
        {
            return self.validate_structure();
        }
        let entity = &self.entities[index];
        let parent_id = entity.parent.as_deref();
        let mut parent = None;
        // The edit changes only a transform in an already validated scene.
        for candidate in &self.entities {
            if candidate.parent.as_deref() == Some(entity.id.as_str()) {
                return self.validate_structure();
            }
            if parent_id == Some(candidate.id.as_str()) {
                parent = Some(candidate);
            }
        }
        let parent_world = if let Some(parent_id) = parent_id {
            let parent = parent.with_context(|| format!("missing parent {parent_id:?}"))?;
            self.path_to_root(parent, self.entity_lookup())?
                .into_iter()
                .rev()
                .try_fold(None, |world, ancestor| {
                    world_matrix(ancestor, world).map(Some)
                })?
        } else {
            None
        };
        world_matrix(entity, parent_world).map(|_| ())
    }

    pub(crate) fn reparent_keep_world(
        &mut self,
        moved: usize,
        parent: Option<String>,
    ) -> Result<()> {
        let parent_index = parent
            .as_ref()
            .map(|id| {
                self.entities
                    .iter()
                    .position(|row| row.id == *id)
                    .with_context(|| format!("unknown parent {id:?}"))
            })
            .transpose()?;
        let (order, parents) = self.layout()?;
        let mut ancestor = parent_index;
        while let Some(index) = ancestor {
            ensure!(index != moved, "Reparenting would create a hierarchy cycle");
            ancestor = parents[index];
        }

        let mut worlds = vec![Mat4::IDENTITY; self.entities.len()];
        for &index in &order {
            worlds[index] = world_matrix(&self.entities[index], parents[index].map(|p| worlds[p]))?;
        }
        let parent_world = parent_index.map(|index| worlds[index]);
        let relative =
            parent_world.unwrap_or(Mat4::IDENTITY).as_dmat4().inverse() * worlds[moved].as_dmat4();
        let linear = DMat3::from_mat4(relative);
        let mut entity = self.entities[moved].clone();
        let sign = entity
            .transform
            .scale
            .iter()
            .fold(1.0, |sign, value| sign * f64::from(value.signum()));
        // A reflected parent can require a different local handedness.
        if linear.determinant().signum() != sign {
            entity.transform.scale[0] = -entity.transform.scale[0];
        }
        entity.transform = entity.transform.with_local_linear(linear)?;
        entity.transform.translation = relative.w_axis.truncate().as_vec3().to_array();
        entity.parent = parent;
        let rebuilt = world_matrix(&entity, parent_world)?;
        verify_world(worlds[moved], rebuilt, &entity.id)?;
        worlds[moved] = rebuilt;

        let mut affected = vec![false; self.entities.len()];
        affected[moved] = true;
        for index in order {
            if let Some(parent) = parents[index].filter(|&p| affected[p]) {
                let descendant = &self.entities[index];
                let rebuilt = world_matrix(descendant, Some(worlds[parent]))?;
                verify_world(worlds[index], rebuilt, &descendant.id)?;
                worlds[index] = rebuilt;
                affected[index] = true;
            }
        }
        self.entities[moved] = entity;
        Ok(())
    }
}

fn verify_world(expected: Mat4, rebuilt: Mat4, id: &str) -> Result<()> {
    let expected = expected.as_dmat4();
    let rebuilt = rebuilt.as_dmat4();
    let same_basis = (0..3).all(|axis| {
        let before = expected.col(axis);
        rebuilt.col(axis).distance(before) <= before.length() * BASIS_TOLERANCE
    });
    let same_position = (0..3).all(|axis| {
        let before = expected.w_axis[axis];
        (rebuilt.w_axis[axis] - before).abs() <= (4.0e-7 * before.abs()).max(2.0e-5)
    });
    ensure!(
        same_basis && same_position,
        "Authored transform precision cannot preserve the world pose of {id:?}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use glam::EulerRot;

    use super::*;

    #[test]
    fn authored_xyz_preserves_rotations_near_the_middle_axis_limit() -> Result<()> {
        for scale in [[0.6; 3], [-2.0, 3.0, 4.0]] {
            let authored = EntityTransform {
                rotation_degrees: [0.0, 40.0, 0.0],
                scale,
                ..Default::default()
            };
            for middle in [-90.2_f64, -90.0, -89.8, 89.8, 90.0, 90.2] {
                for (first, last) in [(0.0, 0.0), (0.4, -0.3)] {
                    let rotation = DMat3::from_quat(DQuat::from_euler(
                        EulerRot::XYZ,
                        first,
                        middle.to_radians(),
                        last,
                    ));
                    let diagonal = DMat3::from_diagonal(Vec3::from_array(scale).as_dvec3());
                    let linear = rotation * diagonal;
                    let result = authored
                        .with_local_linear(linear)
                        .with_context(|| format!("XYZ rotation at {first}, {middle}°, {last}"))?;
                    assert_eq!(result.scale, scale);
                    assert!((authored_rotation(result) * diagonal).abs_diff_eq(linear, 4.0e-6));
                }
            }
        }
        Ok(())
    }
}
