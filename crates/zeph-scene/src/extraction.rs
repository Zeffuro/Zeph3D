use std::num::NonZeroU32;

use glam::Mat4;
use zeph_schedule::{SystemContext, SystemError};

use super::visual_changes::VisualChanges;
use super::{DrawInstance, Extraction, FIXED_HZ, LocalTransform, Node, Pose, Runtime};

#[derive(Clone, Copy)]
pub(super) struct LocalSample {
    matrix: Mat4,
    basis: [u32; 7],
    stamp: NonZeroU32,
}

fn basis_key(transform: LocalTransform) -> [u32; 7] {
    let [x, y, z, w] = transform.rotation.to_array();
    let s = transform.scale;
    [x, y, z, w, s.x, s.y, s.z].map(f32::to_bits)
}

// Identical endpoints take glam's normalized linear branch at every sample fraction.
fn fixed_basis(pose: &Pose, basis: [u32; 7]) -> bool {
    basis == basis_key(pose.previous) && pose.current.rotation.is_normalized()
}

fn draw(node: &Node, draws: &mut Vec<DrawInstance>, changes: &mut VisualChanges) {
    if let Some(visual) = node.visual {
        let transform = node.visual_transform(node.global);
        if let Some(slot) = node.tracked_visual {
            changes.sample(slot, node.entity, Some(transform));
        }
        draws.push(DrawInstance {
            entity: node.entity,
            transform,
            visual,
        });
    }
}

fn sample_roots<'a, const CACHE: bool>(
    mut poses: impl Iterator<Item = (super::EntityId, &'a Pose)>,
    nodes: &mut [Node],
    keys: &mut [Option<[u32; 7]>],
    draws: &mut Vec<DrawInstance>,
    changes: &mut VisualChanges,
    alpha: f32,
) -> (usize, usize) {
    let mut hits = 0;
    for (index, node) in nodes.iter_mut().enumerate() {
        let Some((entity, pose)) = poses.next() else {
            return (index, hits);
        };
        if node.entity != entity
            || pose.node_index != index
            || node.parent.is_some()
            || !node.visible
        {
            return (index, hits);
        }
        let previous = pose.previous;
        let current = pose.current;
        node.extracted_visible = true;
        if CACHE {
            let basis = basis_key(current);
            let fixed = fixed_basis(pose, basis);
            if fixed && keys[index] == Some(basis) {
                hits += 1;
                let translation = previous.translation.lerp(current.translation, alpha);
                node.global.w_axis = Mat4::IDENTITY * translation.extend(1.0);
            } else {
                node.global = Mat4::IDENTITY * previous.interpolated_matrix(current, alpha);
                keys[index] = fixed.then_some(basis);
            }
        } else {
            node.global = Mat4::IDENTITY * previous.interpolated_matrix(current, alpha);
        }
        draw(node, draws, changes);
    }
    (nodes.len(), hits)
}

fn gather<'a, const CACHE: bool>(
    poses: impl Iterator<Item = (super::EntityId, &'a Pose)>,
    nodes: &[Node],
    samples: &mut [Option<LocalSample>],
    alpha: f32,
    epoch: u32,
) -> usize {
    let mut hits = 0;
    for (entity, pose) in poses {
        let index = pose.node_index;
        if !nodes
            .get(index)
            .is_some_and(|node| node.entity == entity && node.extracted_visible)
        {
            continue;
        }
        let slot = &mut samples[index];
        let basis = if CACHE {
            basis_key(pose.current)
        } else {
            [0; 7]
        };
        let fixed = CACHE && fixed_basis(pose, basis);
        let previous = pose.previous;
        let current = pose.current;
        let stamp = NonZeroU32::new(epoch | u32::from(fixed)).unwrap();
        if fixed
            && let Some(last) = slot
            && last.stamp.get() & 1 != 0
            && last.basis == basis
        {
            hits += 1;
            last.matrix.w_axis = previous
                .translation
                .lerp(current.translation, alpha)
                .extend(1.0);
            last.stamp = stamp;
        } else {
            *slot = Some(LocalSample {
                matrix: previous.interpolated_matrix(current, alpha),
                basis,
                stamp,
            });
        }
    }
    hits
}

impl Runtime {
    pub(super) fn invalidate_poses(&mut self) {
        self.resources
            .get_mut::<Extraction>()
            .expect("extraction resource")
            .dirty = true;
    }
}

pub(super) fn extract(context: &mut SystemContext<'_>) -> Result<(), SystemError> {
    let time = context.time();
    let mut resource = context.resources.get_mut::<Extraction>()?;
    let Extraction {
        nodes,
        local_samples,
        root_keys,
        root_order_mismatch,
        sample_epoch,
        basis_cooldown,
        stationary,
        visible_nodes,
        render_world,
        current_pose,
        sampled_alpha,
        dirty,
        visual_changes,
        ..
    } = &mut *resource;
    let alpha = if *current_pose {
        1.0
    } else {
        time.interpolation_alpha as f32
    };
    // Fixed systems advance the tick. Host edits between ticks invalidate the sample explicitly.
    if !*dirty && *sampled_alpha == Some(alpha) && render_world.tick == time.tick {
        return Ok(());
    }
    let reuse = !*dirty && *stationary && sampled_alpha.is_some();
    *sampled_alpha = Some(alpha);
    render_world.tick = time.tick;
    render_world.sample_seconds = if time.tick == 0 {
        0.0
    } else {
        (time.tick.saturating_sub(1) as f64 + f64::from(alpha)) / f64::from(FIXED_HZ)
    };
    if reuse {
        return Ok(());
    }
    *dirty = true;
    render_world.instances.clear();
    // The low bit records a reusable basis. The epoch rejects missing and remapped slots.
    *sample_epoch = sample_epoch.wrapping_add(2);
    if *sample_epoch == 0 {
        local_samples.clear();
        *sample_epoch = 2;
    }
    let dense = *visible_nodes >= nodes.len().div_ceil(2).max(8);
    let mut start = 0;
    if dense && *visible_nodes == nodes.len() && !*root_order_mismatch {
        let mut query = context.components.query::<Pose>()?;
        let cold = root_keys.len() != nodes.len();
        let draws = &mut render_world.instances;
        let (count, hits) = if *basis_cooldown <= 1 {
            root_keys.resize(nodes.len(), None);
            sample_roots::<true>(query.iter(), nodes, root_keys, draws, visual_changes, alpha)
        } else {
            root_keys.clear();
            sample_roots::<false>(query.iter(), nodes, root_keys, draws, visual_changes, alpha)
        };
        if count == nodes.len() {
            local_samples.clear();
            if *basis_cooldown > 1 {
                *basis_cooldown -= 1;
            } else {
                *basis_cooldown = if !cold && hits < count.div_ceil(4) {
                    16
                } else {
                    0
                };
            }
            *dirty = false;
            return Ok(());
        }
        // The checked prefix already published its draws and changes. Resume at the mismatch.
        start = count;
        // A hidden node can return without a structural change.
        *root_order_mismatch = nodes[start].visible;
    }
    root_keys.clear();
    // Keep individual reads for tiny or mostly hidden scenes.
    if dense {
        let cold = local_samples.is_empty() || *basis_cooldown == 1;
        local_samples.resize(nodes.len(), None);
        let mut query = context.components.query::<Pose>()?;
        if *basis_cooldown <= 1 {
            *basis_cooldown = 0;
            let hits = gather::<true>(query.iter(), nodes, local_samples, alpha, *sample_epoch);
            // Seed one sample after a bypass before judging reuse.
            if !cold && hits < visible_nodes.div_ceil(4) {
                *basis_cooldown = 16;
            }
        } else {
            *basis_cooldown -= 1;
            gather::<false>(query.iter(), nodes, local_samples, alpha, *sample_epoch);
        }
    } else {
        local_samples.clear();
    }
    *visible_nodes = start;
    for index in start..nodes.len() {
        let (parent_global, parent_visible) = nodes[index]
            .parent
            .map_or((Mat4::IDENTITY, true), |parent| {
                (nodes[parent].global, nodes[parent].extracted_visible)
            });
        let node = &mut nodes[index];
        node.extracted_visible = node.visible && parent_visible;
        if !node.extracted_visible {
            if let Some(slot) = node.tracked_visual {
                visual_changes.sample(slot, node.entity, None);
            }
            continue;
        }
        *visible_nodes += 1;
        let local = match local_samples.get(index).and_then(Option::as_ref) {
            Some(local) if local.stamp.get() & !1 == *sample_epoch => local.matrix,
            _ => {
                let pose = context.components.get::<Pose>(node.entity)?;
                pose.previous.interpolated_matrix(pose.current, alpha)
            }
        };
        node.global = parent_global * local;
        draw(node, &mut render_world.instances, visual_changes);
    }
    *dirty = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    mod roots;

    use std::{collections::HashSet, time::Duration};

    use anyhow::Result;
    use glam::{Quat, Vec3};
    use zeph_schedule::Access;

    use super::*;
    use crate::{EntityId, Visual, VisualTransform};

    fn check_matrices(scene: &Runtime) {
        let ex = scene.resources.get::<Extraction>().unwrap();
        let mut globals = Vec::new();
        let mut draws = ex.render_world.instances.iter();
        for node in &ex.nodes {
            let pose = scene.world.get::<Pose>(node.entity).unwrap();
            let local = pose
                .previous
                .interpolated_matrix(pose.current, ex.sampled_alpha.unwrap());
            let parent = node.parent.map_or(Mat4::IDENTITY, |p| globals[p]);
            let expected = parent * local;
            globals.push(expected);
            if !node.extracted_visible {
                continue;
            }
            let bits = |m: Mat4| m.to_cols_array().map(f32::to_bits);
            assert_eq!(bits(node.global), bits(expected));
            if let Some(visual) = node.visual {
                let draw = draws.next().unwrap();
                assert_eq!((draw.entity, draw.visual), (node.entity, visual));
                assert_eq!(bits(draw.transform), bits(node.visual_transform(expected)));
            }
        }
        assert!(draws.next().is_none());
    }

    fn field() -> Result<(Runtime, Vec<EntityId>)> {
        let mut scene = Runtime::default();
        let mut ids = Vec::new();
        for i in 0..32 {
            let local = LocalTransform {
                translation: Vec3::new(i as f32, -0.0, -0.1),
                scale: Vec3::new(-1.0, 0.7, 0.52),
                rotation: Quat::from_rotation_y(i as f32 * 0.13),
            };
            let parent = if i % 4 == 0 {
                None
            } else {
                ids.last().copied()
            };
            ids.push(scene.spawn(parent, local, None, Some(Visual::Cube))?);
        }
        Ok((scene, ids))
    }

    #[test]
    fn stationary_matrices_survive_fractional_samples_but_time_advances() -> Result<()> {
        let (mut scene, ids) = field()?;
        scene.advance(Duration::ZERO)?;
        let epoch = scene.resources.get::<Extraction>().unwrap().sample_epoch;
        for micros in [25_000, 12_301, 80_230, 1, 150_000] {
            let timing = scene.advance(Duration::from_micros(micros))?;
            let ex = scene.resources.get::<Extraction>().unwrap();
            assert_eq!(ex.sample_epoch, epoch);
            assert_eq!(ex.render_world.tick(), timing.time.tick);
            let alpha = timing.time.interpolation_alpha as f32;
            assert_eq!(ex.sampled_alpha, Some(alpha));
            assert_eq!(
                ex.render_world.sample_seconds(),
                ((timing.time.tick - 1) as f64 + f64::from(alpha)) / f64::from(FIXED_HZ)
            );
            check_matrices(&scene);
        }
        scene.publish_translation(ids[0], Vec3::Y)?;
        scene.advance_current_pose(Duration::ZERO)?;
        check_matrices(&scene);
        scene.insert_component(
            ids[4],
            crate::Spin {
                yaw: 0.5,
                pitch: 0.4,
                yaw_rate: 1.0,
                pitch_rate: -0.3,
            },
        )?;
        for _ in 0..4 {
            scene.advance(Duration::from_millis(19))?;
            assert!(!scene.resources.get::<Extraction>().unwrap().stationary);
            check_matrices(&scene);
        }
        Ok(())
    }

    #[test]
    fn late_system_and_basis_edits_keep_fractional_children_exact() -> Result<()> {
        let (mut scene, ids) = field()?;
        let root = ids[0];
        scene.advance_current_pose(Duration::ZERO)?;
        scene.add_fixed_system("slide", Access::new().write::<Pose>(), move |context| {
            let tick = context.time().tick;
            context
                .components
                .get_mut::<Pose>(root)?
                .set_fixed_translation(Vec3::new(tick as f32 * 0.7, -0.0, 0.3))
                .unwrap();
            Ok(())
        });
        for i in 0..24 {
            match i {
                3 => scene.publish_rigid_pose(ids[1], Vec3::X, Quat::from_rotation_x(0.7))?,
                6 | 9 => scene.set_subtree_visible(ids[4], i == 9)?,
                12 => scene.insert_component(ids[1], 3u32)?,
                15 => {
                    scene
                        .resources
                        .get_mut::<Extraction>()
                        .unwrap()
                        .sample_epoch = u32::MAX - 1
                }
                18 => scene.world.get_mut::<Pose>(ids[2])?.node_index = usize::MAX,
                _ => {}
            }
            scene.advance(Duration::from_micros(20_123))?;
            check_matrices(&scene);
            scene.advance_current_pose(Duration::ZERO)?;
            check_matrices(&scene);
            assert!(!scene.resources.get::<Extraction>().unwrap().stationary);
        }
        Ok(())
    }

    #[test]
    fn changing_both_endpoints_between_frames_bypasses_the_cache() -> Result<()> {
        let (mut scene, ids) = field()?;
        scene.advance_current_pose(Duration::ZERO)?;
        for i in 1..=4 {
            for &id in &ids {
                scene.publish_rigid_pose(id, Vec3::Z, Quat::from_rotation_x(i as f32 * 0.1))?;
            }
            scene.advance_current_pose(Duration::ZERO)?;
            check_matrices(&scene);
        }
        assert!(scene.resources.get::<Extraction>().unwrap().basis_cooldown != 0);
        Ok(())
    }

    #[test]
    fn changing_bases_fall_back_then_retry_without_using_stale_samples() -> Result<()> {
        let (mut scene, ids) = field()?;
        scene.add_fixed_system("resize", Access::new().write::<Pose>(), move |context| {
            let tick = context.time().tick;
            for (index, id) in ids.iter().enumerate() {
                let mut pose = context.components.get_mut::<Pose>(*id)?;
                pose.previous = pose.current;
                if tick < 6 && index % 2 == (tick % 2) as usize {
                    pose.current.scale.x += 0.01;
                }
            }
            Ok(())
        });
        scene.advance(Duration::ZERO)?;
        let mut bypassed = false;
        for _ in 0..20 {
            scene.advance(Duration::from_millis(17))?;
            check_matrices(&scene);
            bypassed |= scene.resources.get::<Extraction>().unwrap().basis_cooldown != 0;
        }
        assert!(bypassed);
        let ex = scene.resources.get::<Extraction>().unwrap();
        assert_eq!(ex.basis_cooldown, 0);
        assert!(
            ex.local_samples
                .iter()
                .all(|slot| slot.unwrap().stamp.get() & 1 == 1)
        );
        Ok(())
    }

    #[test]
    fn repeated_samples_reuse_the_world_until_a_host_edit() -> Result<()> {
        let mut scene = Runtime::default();
        let root = scene.spawn(None, LocalTransform::default(), None, None)?;
        let child = scene.spawn(
            Some(root),
            LocalTransform::default(),
            None,
            Some(Visual::Cube),
        )?;
        for _ in 0..6 {
            scene.spawn(None, LocalTransform::default(), None, None)?;
        }
        scene.advance_current_pose(Duration::ZERO)?;
        scene.track_extracted_visual_changes([child])?;
        scene.advance_current_pose(Duration::from_millis(1))?;
        // A second extraction would switch to the bulk path after seeing eight visible nodes.
        assert!(
            scene
                .resources
                .get::<Extraction>()
                .unwrap()
                .local_samples
                .is_empty()
        );
        let check = |scene: &mut Runtime, expected: Vec3| -> Result<()> {
            scene.advance_current_pose(Duration::ZERO)?;
            scene.advance_current_pose(Duration::ZERO)?;
            scene.with_render_world(|world| {
                assert_eq!(world.tick(), 0);
                assert_eq!(world.instances()[0].transform.w_axis.truncate(), expected);
            });
            let mut changed = HashSet::new();
            scene.take_extracted_visual_changes(&mut changed);
            assert_eq!(changed, HashSet::from([child]));
            Ok(())
        };
        scene.publish_translation(root, Vec3::X)?;
        check(&mut scene, Vec3::X)?;
        scene.publish_rigid_pose(root, Vec3::Y, Quat::IDENTITY)?;
        check(&mut scene, Vec3::Y)?;
        scene.set_visual_transform(child, VisualTransform::new(Vec3::Z, 0.)?)?;
        check(&mut scene, Vec3::Y + Vec3::Z)?;
        let added = scene.spawn(None, LocalTransform::default(), None, Some(Visual::Cube))?;
        scene.advance_current_pose(Duration::ZERO)?;
        scene.with_render_world(|world| assert_eq!(world.instances()[1].entity, added));
        scene.set_subtree_visible(root, false)?;
        scene.advance_current_pose(Duration::ZERO)?;
        scene.with_render_world(|world| {
            assert_eq!(world.instances().len(), 1);
            assert_eq!(world.instances()[0].entity, added);
        });
        Ok(())
    }

    #[test]
    fn static_edit_refreshes_visual_change_tracking_once() -> Result<()> {
        let mut scene = Runtime::default();
        let local = LocalTransform::default();
        let id = scene.spawn(None, local, None, Some(Visual::Cube))?;
        scene.advance_current_pose(Duration::ZERO)?;
        scene.track_extracted_visual_changes([id])?;
        let mut edit = scene.prepare_static_transform_edit(&[(id, local)]).unwrap();
        let moved = LocalTransform {
            translation: Vec3::Y,
            ..local
        };
        assert_eq!(
            scene.edit_static_transforms(&mut edit, &[moved], |_| Ok(()))?,
            Some(())
        );
        let mut changed = HashSet::new();
        scene.advance_current_pose(Duration::ZERO)?;
        scene.take_extracted_visual_changes(&mut changed);
        assert_eq!(changed, HashSet::from([id]));
        scene.advance_current_pose(Duration::ZERO)?;
        scene.take_extracted_visual_changes(&mut changed);
        assert!(changed.is_empty());
        Ok(())
    }

    #[test]
    fn pending_ticks_and_fractional_samples_refresh_at_the_same_elapsed_time() -> Result<()> {
        let mut scene = Runtime::default();
        let id = scene.spawn(None, LocalTransform::default(), None, Some(Visual::Cube))?;
        scene.add_fixed_system("move", Access::new().write::<Pose>(), move |context| {
            let tick = context.time().tick;
            context
                .components
                .get_mut::<Pose>(id)?
                .set_fixed_translation(Vec3::X * tick as f32)
                .unwrap();
            Ok(())
        });
        let position =
            |scene: &Runtime| scene.with_render_world(|w| w.instances()[0].transform.w_axis.x);
        let first = scene.advance_current_pose(Duration::from_millis(175))?;
        assert_eq!(first.pending_ticks, 2);
        assert_eq!(position(&scene), 8.);
        let next = scene.advance_current_pose(Duration::ZERO)?;
        assert_eq!(next.fixed_steps, 2);
        assert_eq!(position(&scene), 10.);
        scene.advance(Duration::ZERO)?;
        assert_eq!(position(&scene), 9.5);
        scene.advance(Duration::from_millis(5))?;
        assert_eq!(position(&scene), 9.8);
        scene.advance_current_pose(Duration::ZERO)?;
        assert_eq!(position(&scene), 10.);
        Ok(())
    }
}
