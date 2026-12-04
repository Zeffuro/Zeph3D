use std::{collections::HashSet, mem, num::NonZeroUsize};

use anyhow::{Context, Result, ensure};
use glam::Mat4;

use super::{EntityId, Extraction, Runtime};

#[derive(Default)]
pub(super) struct VisualChanges {
    samples: Vec<Option<Mat4>>,
    pending: HashSet<EntityId>,
}

impl VisualChanges {
    pub(super) fn sample(&mut self, slot: NonZeroUsize, entity: EntityId, pose: Option<Mat4>) {
        let last = &mut self.samples[slot.get() - 1];
        if *last != pose {
            *last = pose;
            self.pending.insert(entity);
        }
    }
}

impl Runtime {
    /// Track changes since the current extraction for a fixed set of visual entities.
    pub fn track_extracted_visual_changes(
        &mut self,
        entities: impl IntoIterator<Item = EntityId>,
    ) -> Result<()> {
        let mut extraction = self
            .resources
            .get_mut::<Extraction>()
            .expect("extraction resource");
        let Extraction {
            nodes,
            indices,
            render_world,
            sampled_alpha,
            visual_changes,
            ..
        } = &mut *extraction;
        ensure!(
            sampled_alpha.is_some(),
            "sample the scene before tracking visual changes"
        );
        ensure!(
            visual_changes.samples.is_empty(),
            "visual change tracking is already enabled"
        );
        let mut tracked = entities
            .into_iter()
            .map(|entity| {
                let &index = indices
                    .get(&entity)
                    .context("visual entity is outside this scene")?;
                ensure!(
                    nodes[index].visual.is_some(),
                    "tracked entity has no visual"
                );
                Ok(index)
            })
            .collect::<Result<Vec<_>>>()?;
        tracked.sort_unstable();
        tracked.dedup();
        if tracked.is_empty() {
            return Ok(());
        }
        visual_changes.samples.resize(tracked.len(), None);
        for (slot, index) in tracked.into_iter().enumerate() {
            nodes[index].tracked_visual = NonZeroUsize::new(slot + 1);
        }
        for instance in render_world.instances() {
            if let Some(slot) = nodes[indices[&instance.entity]].tracked_visual {
                visual_changes.samples[slot.get() - 1] = Some(instance.transform);
            }
        }
        Ok(())
    }

    /// Replace the caller's set with entities changed across all extractions since the last take.
    pub fn take_extracted_visual_changes(&mut self, changed: &mut HashSet<EntityId>) {
        let mut extraction = self
            .resources
            .get_mut::<Extraction>()
            .expect("extraction resource");
        changed.clear();
        mem::swap(changed, &mut extraction.visual_changes.pending);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use glam::{Quat, Vec3};

    use super::*;
    use crate::{LocalTransform, Visual};

    #[test]
    fn extracted_visual_changes_accumulate_until_consumed() -> Result<()> {
        let mut runtime = Runtime::default();
        let root = runtime.spawn(None, LocalTransform::default(), None, None)?;
        let branch = runtime.spawn(Some(root), LocalTransform::default(), None, None)?;
        let child = runtime.spawn(
            Some(branch),
            LocalTransform {
                translation: Vec3::X,
                ..Default::default()
            },
            None,
            Some(Visual::Cube),
        )?;
        let sibling = runtime.spawn(
            Some(root),
            LocalTransform::default(),
            None,
            Some(Visual::Cube),
        )?;
        let untracked = runtime.spawn(
            Some(root),
            LocalTransform::default(),
            None,
            Some(Visual::Cube),
        )?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.track_extracted_visual_changes([child, sibling])?;
        let mut changed = HashSet::from([untracked]);
        runtime.take_extracted_visual_changes(&mut changed);
        assert!(changed.is_empty());

        runtime.publish_rigid_pose(branch, Vec3::Y, Quat::from_rotation_z(0.5))?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.publish_translation(sibling, Vec3::Z)?;
        runtime.publish_translation(untracked, Vec3::X)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.take_extracted_visual_changes(&mut changed);
        assert_eq!(changed, HashSet::from([child, sibling]));
        let model = runtime.extracted_visual_transform(child).unwrap();
        assert!(
            model
                .transform_point3(Vec3::ZERO)
                .abs_diff_eq(Vec3::Y + Quat::from_rotation_z(0.5) * Vec3::X, 1e-6,)
        );
        runtime.with_render_world(|world| {
            assert_eq!(
                world
                    .instances()
                    .iter()
                    .find(|draw| draw.entity == child)
                    .unwrap()
                    .transform,
                model
            );
        });
        assert_eq!(runtime.extracted_visual_transform(child), Some(model));
        runtime.take_extracted_visual_changes(&mut changed);
        assert!(changed.is_empty());

        let initial = runtime.extracted_visual_transform(sibling);
        runtime.publish_rigid_pose(sibling, Vec3::Z, Quat::from_rotation_y(0.5))?;
        runtime.advance_current_pose(Duration::ZERO)?;
        assert_ne!(runtime.extracted_visual_transform(sibling), initial);
        runtime.publish_rigid_pose(sibling, Vec3::Z, Quat::IDENTITY)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.take_extracted_visual_changes(&mut changed);
        assert_eq!(runtime.extracted_visual_transform(sibling), initial);
        assert_eq!(changed, HashSet::from([sibling]));
        Ok(())
    }

    #[test]
    fn extracted_visual_changes_follow_offsets_and_inherited_visibility() -> Result<()> {
        let mut runtime = Runtime::default();
        let root = runtime.spawn(None, LocalTransform::default(), None, None)?;
        let child = runtime.spawn(
            Some(root),
            LocalTransform::default(),
            None,
            Some(Visual::Cube),
        )?;
        assert!(runtime.track_extracted_visual_changes([child]).is_err());
        runtime.advance_current_pose(Duration::ZERO)?;
        assert!(
            runtime
                .track_extracted_visual_changes([child, root])
                .is_err()
        );
        runtime.set_visual_offset(child, Vec3::X)?;
        runtime.track_extracted_visual_changes([child, child])?;
        let mut changed = HashSet::new();

        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.take_extracted_visual_changes(&mut changed);
        assert_eq!(changed, HashSet::from([child]));
        assert_eq!(runtime.extracted_visual_position(child), Some(Vec3::X));
        runtime.set_visual_offset(child, Vec3::X)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.take_extracted_visual_changes(&mut changed);
        assert!(changed.is_empty());

        runtime.set_subtree_visible(root, false)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.take_extracted_visual_changes(&mut changed);
        assert_eq!(changed, HashSet::from([child]));
        assert_eq!(runtime.extracted_visual_transform(child), None);
        runtime.set_visual_offset(child, Vec3::Y)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.take_extracted_visual_changes(&mut changed);
        assert!(changed.is_empty());

        runtime.set_subtree_visible(root, true)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.take_extracted_visual_changes(&mut changed);
        assert_eq!(changed, HashSet::from([child]));
        assert_eq!(runtime.extracted_visual_position(child), Some(Vec3::Y));
        assert!(runtime.track_extracted_visual_changes([child]).is_err());
        Ok(())
    }
}
