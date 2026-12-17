use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use glam::{Mat4, Vec3};

use crate::{EntityId, Extraction, Runtime};

#[derive(Default)]
pub struct VisualSlot(usize);

#[derive(Clone, Debug, Default)]
pub struct VisualTransform(Option<Arc<Mat4>>);

impl VisualTransform {
    pub fn new(offset: Vec3, yaw_degrees: f32) -> Result<Self> {
        ensure!(offset.is_finite(), "invalid visual offset");
        ensure!(
            (-180.0..=180.0).contains(&yaw_degrees),
            "visual yaw must be between -180 and 180 degrees"
        );
        Ok(Self(Self::local_matrix(offset, yaw_degrees).map(Arc::new)))
    }

    /// Compose validated model-local values as `T(offset) * R_y(yaw)`. Identity returns `None`.
    pub fn local_matrix(offset: Vec3, yaw_degrees: f32) -> Option<Mat4> {
        if yaw_degrees == 0.0 {
            return (offset != Vec3::ZERO).then(|| Mat4::from_translation(offset));
        }
        let mut local = Mat4::from_rotation_y(yaw_degrees.to_radians());
        local.w_axis = offset.extend(1.0);
        Some(local)
    }

    pub fn is_identity(&self) -> bool {
        self.0.is_none()
    }

    pub fn apply(&self, world: Mat4) -> Mat4 {
        self.0.as_ref().map_or(world, |local| world * **local)
    }

    fn with_offset(&self, offset: Vec3) -> Result<Self> {
        ensure!(offset.is_finite(), "invalid visual offset");
        let mut local = self.0.as_deref().copied().unwrap_or(Mat4::IDENTITY);
        local.w_axis = offset.extend(1.0);
        Ok(Self((local != Mat4::IDENTITY).then(|| Arc::new(local))))
    }
}

impl Runtime {
    pub fn extracted_transform(&self, entity: EntityId) -> Option<Mat4> {
        let extraction = self
            .resources
            .get::<Extraction>()
            .expect("extraction resource");
        let node = &extraction.nodes[*extraction.indices.get(&entity)?];
        node.extracted_visible.then_some(node.global)
    }

    pub fn extracted_visual_position(&self, entity: EntityId) -> Option<Vec3> {
        self.extracted_visual_transform(entity)
            .map(|transform| transform.w_axis.truncate())
    }

    pub fn extracted_visual_transform(&self, entity: EntityId) -> Option<Mat4> {
        self.visual_transform_reader()(entity, &mut VisualSlot::default())
    }

    /// Reuse a slot across frames. Prefab retirement can move the requested node.
    pub fn visual_transform_reader(
        &self,
    ) -> impl Fn(EntityId, &mut VisualSlot) -> Option<Mat4> + '_ {
        let extraction = self.resources.get::<Extraction>();
        move |entity, slot| {
            let extraction = extraction.as_deref()?;
            let node = match extraction.nodes.get(slot.0) {
                Some(node) if node.entity == entity => node,
                _ => {
                    slot.0 = *extraction.indices.get(&entity)?;
                    &extraction.nodes[slot.0]
                }
            };
            (node.extracted_visible && node.visual.is_some())
                .then(|| node.visual_transform(node.global))
        }
    }

    pub fn set_visual_offset(&mut self, entity: EntityId, offset: Vec3) -> Result<()> {
        self.update_visual_transform(entity, |visual| visual.with_offset(offset))
    }

    pub fn set_visual_transform(
        &mut self,
        entity: EntityId,
        local_visual: VisualTransform,
    ) -> Result<()> {
        self.update_visual_transform(entity, |_| Ok(local_visual))
    }

    fn update_visual_transform(
        &mut self,
        entity: EntityId,
        update: impl FnOnce(&VisualTransform) -> Result<VisualTransform>,
    ) -> Result<()> {
        let mut extraction = self
            .resources
            .get_mut::<Extraction>()
            .expect("extraction resource");
        let index = *extraction
            .indices
            .get(&entity)
            .context("visual transform entity is outside this scene")?;
        let local = &mut extraction.nodes[index].local_visual;
        *local = update(local)?;
        extraction.dirty = true;
        #[cfg(any(feature = "luau", feature = "wasm"))]
        self.property_topology.node_added();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use glam::Quat;

    use super::*;
    use crate::{LocalTransform, Visual};

    #[test]
    fn visual_slot_tracks_current_visibility_and_local_offsets() -> Result<()> {
        let mut scene = Runtime::default();
        let parent = scene.spawn(None, LocalTransform::default(), None, None)?;
        let actor = scene.spawn(
            Some(parent),
            LocalTransform::default(),
            None,
            Some(Visual::Cube),
        )?;
        let mut slot = VisualSlot::default();
        scene.advance_current_pose(Duration::ZERO)?;
        {
            let read = scene.visual_transform_reader();
            assert_eq!(read(actor, &mut slot), Some(Mat4::IDENTITY));
            assert_eq!(read(parent, &mut slot), None);
            assert_eq!(read(actor, &mut slot), Some(Mat4::IDENTITY));
        }
        scene.set_subtree_visible(parent, false)?;
        scene.advance_current_pose(Duration::ZERO)?;
        assert_eq!(scene.visual_transform_reader()(actor, &mut slot), None);
        scene.set_visual_offset(actor, Vec3::X)?;
        scene.set_subtree_visible(parent, true)?;
        scene.publish_translation(parent, Vec3::Y)?;
        scene.advance_current_pose(Duration::ZERO)?;
        assert_eq!(
            scene.visual_transform_reader()(actor, &mut slot),
            Some(Mat4::from_translation(Vec3::X + Vec3::Y))
        );
        Ok(())
    }

    #[test]
    fn visual_yaw_preserves_legacy_matrices_and_rejects_invalid_values() -> Result<()> {
        let world =
            Mat4::from_scale_rotation_translation(Vec3::Y, Quat::from_rotation_x(0.7), Vec3::Z);
        let bits = |matrix: Mat4| matrix.to_cols_array().map(f32::to_bits);
        assert_eq!(
            bits(VisualTransform::new(Vec3::ZERO, -0.0)?.apply(world)),
            bits(world)
        );
        assert_eq!(
            bits(VisualTransform::new(Vec3::ONE, 0.0)?.apply(world)),
            bits(world * Mat4::from_translation(Vec3::ONE))
        );
        for yaw in [-180.0, 180.0] {
            let transform = VisualTransform::new(Vec3::ZERO, yaw)?;
            assert!(
                transform
                    .apply(Mat4::IDENTITY)
                    .transform_vector3(Vec3::Z)
                    .abs_diff_eq(Vec3::NEG_Z, 1e-6)
            );
        }
        for yaw in [-180.01, 180.01, f32::NAN, f32::INFINITY] {
            assert!(VisualTransform::new(Vec3::ZERO, yaw).is_err());
        }
        assert!(VisualTransform::new(Vec3::splat(f32::INFINITY), 90.0).is_err());
        Ok(())
    }

    #[test]
    fn visual_yaw_follows_the_rigid_pose_without_turning_children() -> Result<()> {
        let mut runtime = Runtime::default();
        let actor = runtime.spawn(
            None,
            LocalTransform {
                scale: Vec3::new(2.0, 3.0, 4.0),
                ..Default::default()
            },
            None,
            Some(Visual::SkinnedEntity(0)),
        )?;
        let child = runtime.spawn(
            Some(actor),
            LocalTransform {
                translation: Vec3::Z,
                ..Default::default()
            },
            None,
            Some(Visual::Mesh(0)),
        )?;
        runtime.set_visual_transform(actor, VisualTransform::new(Vec3::X, 90.0)?)?;
        let root_rotation = Quat::from_rotation_y(0.7);
        runtime.publish_rigid_pose(actor, Vec3::Y, root_rotation)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        let world = runtime.extracted_transform(actor).unwrap();
        let model = runtime.extracted_visual_transform(actor).unwrap();
        let fixed_model = runtime.fixed_visual_transform(actor).unwrap();
        assert!(fixed_model.abs_diff_eq(model, 1e-6));
        runtime.with_render_world(|draws| assert_eq!(draws.instances()[0].transform, model));
        assert!(
            model
                .transform_point3(Vec3::ZERO)
                .abs_diff_eq(world.transform_point3(Vec3::X), 1e-6)
        );
        assert!(
            model
                .transform_vector3(Vec3::Z)
                .abs_diff_eq(world.transform_vector3(Vec3::X), 1e-6)
        );
        assert_eq!(
            runtime.extracted_visual_position(child),
            Some(world.transform_point3(Vec3::Z))
        );
        let (position, rotation) = runtime.fixed_rigid_transform(actor).unwrap();
        assert_eq!(position, Vec3::Y);
        assert!(rotation.abs_diff_eq(root_rotation, 1e-6));

        assert!(
            runtime
                .set_visual_offset(actor, Vec3::splat(f32::NAN))
                .is_err()
        );
        assert_eq!(runtime.fixed_visual_transform(actor), Some(fixed_model));
        runtime.set_visual_offset(actor, Vec3::Z)?;
        let shifted = runtime.fixed_visual_transform(actor).unwrap();
        assert_eq!(shifted.z_axis, fixed_model.z_axis);
        assert!(
            shifted
                .w_axis
                .truncate()
                .abs_diff_eq(world.transform_point3(Vec3::Z), 1e-6)
        );
        runtime.set_visual_transform(actor, VisualTransform::default())?;
        assert!(
            runtime
                .fixed_visual_transform(actor)
                .unwrap()
                .abs_diff_eq(world, 1e-6)
        );
        Ok(())
    }
}
