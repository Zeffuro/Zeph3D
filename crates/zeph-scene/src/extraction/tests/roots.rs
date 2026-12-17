use super::*;
use crate::Spin;

const STEP: Duration = Duration::from_millis(17);

fn field(spin: Option<Spin>) -> Result<(Runtime, Vec<EntityId>)> {
    let mut scene = Runtime::default();
    let mut ids = Vec::new();
    for i in 0..16 {
        let local = LocalTransform {
            translation: Vec3::new(i as f32, -0.0, -0.1),
            rotation: Quat::from_rotation_y(i as f32 * -0.13),
            scale: Vec3::new(-1.0, 0.7, 0.52),
        };
        let visual = (i != 1).then_some(Visual::Mesh(i));
        ids.push(scene.spawn(None, local, spin, visual)?);
    }
    scene.set_visual_transform(ids[2], VisualTransform::new(Vec3::Y, 37.0)?)?;
    scene.advance_current_pose(Duration::ZERO)?;
    scene.set_visual_offset(ids[3], Vec3::X)?;
    scene.advance_current_pose(Duration::ZERO)?;
    check_matrices(&scene);
    let ex = scene.resources.get::<Extraction>().unwrap();
    assert_eq!(ex.root_keys.len(), ids.len());
    assert!(ex.root_keys.iter().all(Option::is_some));
    assert!(ex.local_samples.is_empty());
    drop(ex);
    Ok((scene, ids))
}

#[test]
fn translating_roots_preserve_fractional_draws_time_and_changes() -> Result<()> {
    let (mut scene, ids) = field(None)?;
    let moving = ids[2];
    scene.track_extracted_visual_changes([ids[0], moving, ids[3]])?;
    scene.add_fixed_system("slide", Access::new().write::<Pose>(), move |context| {
        let tick = context.time().tick;
        context
            .components
            .get_mut::<Pose>(moving)?
            .set_fixed_translation(Vec3::new(tick as f32 * 0.7, -0.0, -0.3))
            .unwrap();
        Ok(())
    });
    let mut changed = HashSet::new();
    for elapsed in [25_000, 175_000, 0, 11_300] {
        let timing = scene.advance(Duration::from_micros(elapsed))?;
        check_matrices(&scene);
        {
            let ex = scene.resources.get::<Extraction>().unwrap();
            let alpha = timing.time.interpolation_alpha as f32;
            assert_eq!(ex.sampled_alpha, Some(alpha));
            assert_eq!(ex.render_world.tick(), timing.time.tick);
            assert_eq!(
                ex.render_world.sample_seconds(),
                ((timing.time.tick - 1) as f64 + f64::from(alpha)) / f64::from(FIXED_HZ)
            );
            assert_eq!(ex.root_keys.len(), ids.len());
            assert_eq!(ex.basis_cooldown, 0);
            assert!(ex.local_samples.is_empty());
        }
        scene.advance_current_pose(Duration::ZERO)?;
        check_matrices(&scene);
        scene.take_extracted_visual_changes(&mut changed);
        assert_eq!(changed, HashSet::from([moving]));
        scene.advance_current_pose(Duration::ZERO)?;
        scene.take_extracted_visual_changes(&mut changed);
        assert!(changed.is_empty());
    }
    Ok(())
}

#[test]
fn rotating_roots_bypass_keys_and_retry_after_cooldown() -> Result<()> {
    let (mut scene, ids) = field(Some(Spin {
        yaw: 0.2,
        pitch: -0.3,
        yaw_rate: 1.0,
        pitch_rate: 0.4,
    }))?;
    let mut bypassed = false;
    let mut retried = false;
    for _ in 0..22 {
        scene.advance(STEP)?;
        check_matrices(&scene);
        let ex = scene.resources.get::<Extraction>().unwrap();
        assert!(!ex.root_order_mismatch);
        assert!(ex.local_samples.is_empty());
        if ex.root_keys.is_empty() {
            assert_ne!(ex.basis_cooldown, 0);
            bypassed = true;
        } else {
            assert_eq!(ex.root_keys.len(), ids.len());
            assert!(ex.root_keys.iter().all(Option::is_none));
            retried |= bypassed && ex.basis_cooldown == 0;
        }
    }
    assert!(bypassed && retried);
    Ok(())
}

#[test]
fn late_hidden_and_parented_nodes_keep_the_checked_prefix() -> Result<()> {
    let (mut scene, ids) = field(None)?;
    let mut changed = HashSet::new();
    scene.track_extracted_visual_changes([ids[2], ids[13], ids[15]])?;
    scene.publish_translation(ids[2], Vec3::Z)?;
    scene.set_subtree_visible(ids[13], false)?;
    scene.set_visual_offset(ids[15], Vec3::Y)?;
    scene.advance_current_pose(Duration::ZERO)?;
    check_matrices(&scene);
    assert!(scene.extracted_transform(ids[13]).is_none());
    scene.take_extracted_visual_changes(&mut changed);
    assert_eq!(changed, HashSet::from([ids[2], ids[13], ids[15]]));
    scene.set_subtree_visible(ids[13], true)?;
    scene.advance_current_pose(Duration::ZERO)?;
    scene.publish_translation(ids[0], Vec3::X)?;
    scene.advance_current_pose(Duration::ZERO)?;
    check_matrices(&scene);
    assert_eq!(
        scene.resources.get::<Extraction>().unwrap().root_keys.len(),
        ids.len()
    );
    scene.take_extracted_visual_changes(&mut changed);
    assert_eq!(changed, HashSet::from([ids[13]]));

    scene.spawn(
        Some(ids[2]),
        LocalTransform::default(),
        None,
        Some(Visual::Cube),
    )?;
    scene.advance_current_pose(Duration::ZERO)?;
    scene.publish_translation(ids[2], Vec3::X)?;
    scene.advance_current_pose(Duration::ZERO)?;
    check_matrices(&scene);
    let ex = scene.resources.get::<Extraction>().unwrap();
    assert!(ex.root_order_mismatch && ex.root_keys.is_empty());
    assert_eq!(ex.visible_nodes, ids.len() + 1);
    Ok(())
}

#[test]
fn stale_indices_and_reordered_archetypes_use_checked_gather_after_rollover() -> Result<()> {
    for reorder in [false, true] {
        let (mut scene, ids) = field(None)?;
        scene.track_extracted_visual_changes([ids[2], ids[13], ids[15]])?;
        if reorder {
            scene.insert_component(ids[13], 7_u32)?;
        } else {
            scene.world.get_mut::<Pose>(ids[13])?.node_index = 2;
        }
        scene
            .resources
            .get_mut::<Extraction>()
            .unwrap()
            .sample_epoch = u32::MAX - 1;
        scene.publish_translation(ids[2], Vec3::Y)?;
        scene.publish_rigid_pose(ids[13], Vec3::Z, Quat::from_rotation_x(0.7))?;
        scene.advance_current_pose(Duration::ZERO)?;
        check_matrices(&scene);
        let mut changed = HashSet::new();
        scene.take_extracted_visual_changes(&mut changed);
        assert_eq!(changed, HashSet::from([ids[2], ids[13]]));
        let ex = scene.resources.get::<Extraction>().unwrap();
        assert!(ex.root_order_mismatch && ex.root_keys.is_empty());
        assert_eq!(ex.sample_epoch, 2);
        assert_eq!(ex.local_samples[13].is_some(), reorder);
    }
    Ok(())
}

#[test]
fn missing_final_pose_keeps_the_sample_dirty_and_preserves_valid_draws() -> Result<()> {
    let (mut scene, ids) = field(None)?;
    let last = ids[15];
    scene.track_extracted_visual_changes([ids[2], last])?;
    scene.publish_translation(ids[2], Vec3::Z)?;
    scene.world.remove::<Pose>(last)?;
    let err = scene.advance_current_pose(Duration::ZERO).unwrap_err();
    assert!(matches!(
        err.root_cause().downcast_ref::<zeph_ecs::EntityError>(),
        Some(zeph_ecs::EntityError::MissingComponent { entity, .. }) if *entity == last
    ));
    {
        let ex = scene.resources.get::<Extraction>().unwrap();
        assert!(ex.dirty && ex.root_keys.is_empty());
        assert_eq!(ex.render_world.instances.len(), ids.len() - 2);
    }
    let mut changed = HashSet::new();
    scene.take_extracted_visual_changes(&mut changed);
    assert_eq!(changed, HashSet::from([ids[2]]));
    Ok(())
}

#[test]
fn static_edit_then_host_restore_does_not_reuse_the_edited_basis() -> Result<()> {
    let (mut scene, ids) = field(None)?;
    let id = ids[2];
    let original = scene.world.get::<Pose>(id)?.current;
    let mut edit = scene
        .prepare_static_transform_edit(&[(id, original)])
        .unwrap();
    let rotated = LocalTransform {
        rotation: Quat::from_rotation_z(0.5),
        ..original
    };
    assert_eq!(
        scene.edit_static_transforms(&mut edit, &[rotated], |_| Ok(()))?,
        Some(())
    );
    scene.publish_rigid_pose(id, original.translation, original.rotation)?;
    scene.advance_current_pose(Duration::ZERO)?;
    check_matrices(&scene);
    Ok(())
}

#[cfg(any(feature = "luau", feature = "wasm"))]
#[test]
fn replacement_prefab_with_the_same_basis_overwrites_the_initial_identity() -> Result<()> {
    use crate::{prefab_spawn::PrefabSpawnNode, script_state::ScriptState};

    let (mut scene, ids) = field(None)?;
    let owner = ids[0];
    scene.set_prefab_spawn_capacity(2, 72);
    scene.register_spawn_prefab(
        "box",
        vec![PrefabSpawnNode {
            parent: None,
            local: LocalTransform {
                rotation: Quat::from_rotation_x(0.6),
                ..LocalTransform::default()
            },
            visual: Some(Visual::Cube),
            visual_transform: VisualTransform::default(),
            visible: true,
        }],
        36,
    )?;
    scene.enable_prefab_spawn_for(owner, ["box"])?;
    let first = scene
        .resources
        .get_mut::<ScriptState>()
        .unwrap()
        .prefab_spawns
        .spawn(owner, "box", Vec3::Y)?;
    scene.advance_current_pose(STEP)?;
    scene.advance_current_pose(STEP)?;
    let previous = {
        let ex = scene.resources.get::<Extraction>().unwrap();
        assert_eq!(ex.root_keys.len(), ids.len() + 1);
        ex.nodes.last().unwrap().entity
    };
    {
        let mut state = scene.resources.get_mut::<ScriptState>().unwrap();
        assert!(state.prefab_spawns.despawn(owner, first));
        state.prefab_spawns.spawn(owner, "box", Vec3::X)?;
    }
    scene.advance_current_pose(STEP)?;
    check_matrices(&scene);
    let ex = scene.resources.get::<Extraction>().unwrap();
    assert_eq!(ex.root_keys.len(), ids.len() + 1);
    assert_ne!(ex.nodes.last().unwrap().entity, previous);
    Ok(())
}
