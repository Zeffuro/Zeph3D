use super::*;
use crate::{
    Pose, Visual,
    prefab_spawn::{PrefabSpawnEvent, PrefabSpawnNode, ScriptRecipes},
};

#[test]
fn discovered_transforms_commit_the_composed_branch_or_roll_back_together() -> Result<()> {
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    let denied = scene.spawn(None, LocalTransform::default(), None, None)?;
    let actor = scene.spawn(None, LocalTransform::default(), None, None)?;
    let parent = scene.spawn(Some(actor), LocalTransform::default(), None, None)?;
    let child_local = LocalTransform {
        translation: 3. * Vec3::X,
        ..LocalTransform::default()
    };
    let child = scene.spawn(Some(parent), child_local, None, Some(Visual::Cube))?;
    scene.bind_script_outline(child, outline())?;
    scene.attach_luau(
        denied,
        "read-only actor",
        r#"
        return function()
            local direction = {x=1,y=0,z=0}
            local actor = assert(physics.raycast3d({x=0,y=0,z=0}, direction, 4).entity)
            actor.transform.translation = direction
            return {}
        end"#,
        0.,
    )?;
    scene.attach_luau(
        owner,
        "discovered branch",
        r#"
        local origin, direction = {x=0,y=0,z=0}, {x=1,y=0,z=0}
        return function(tick)
            local actor = assert(physics.raycast3d(origin, direction, 4).entity)
            local parent = assert(actor:child(1))
            local child = assert(parent:child(1))
            if tick == 1 then
                assert(parent.transform.scale.x == 1 and child:translation().x == 3)
                return {}
            end
            if tick == 2 then
                parent.transform.scale = {x=500000,y=2,z=3}
                parent.transform.rotation_degrees = {x=0,y=0,z=90}
                parent.transform.translation = {x=4,y=0,z=0}
                parent.transform.translation = origin
                child.transform.translation = direction
                child.transform.scale = {x=1,y=4,z=2}
                assert(parent.transform.scale.x == 500000)
                assert(math.abs(parent.transform.rotation_degrees.z - 90) < 0.001)
                assert(parent:translation().x == 0)
                assert(child:translation().x == 1 and child.transform.translation.x == 1)
                assert(child.transform.scale.y == 4)
                return {}
            end
            parent.transform.scale = {x=600000,y=2,z=3}
            child.transform.translation = {x=3,y=0,z=0}
            child.outline.enabled = true
            return {{1,9,0,0}}
        end"#,
        0.,
    )?;
    let source = TestWorld(Cell::new(Some(actor)));
    with_ray_source(&source, || scene.advance_current_pose(TICK))?;
    let fault = scene
        .luau_fault(denied)
        .expect("actor transform is read-only");
    assert!(fault.contains("read-only"), "{fault}");
    scene.allow_runtime_transform_writes(parent)?;
    scene.allow_runtime_transform_writes(child)?;
    with_ray_source(&source, || scene.advance_current_pose(TICK))?;
    assert_eq!(scene.luau_fault(owner), None);
    let local = |scene: &Runtime, entity| scene.world.get::<Pose>(entity).unwrap().current;
    let parent_pose = local(&scene, parent);
    let child_pose = local(&scene, child);
    assert_eq!(parent_pose.scale, Vec3::new(500_000., 2., 3.));
    assert_eq!(child_pose.translation, Vec3::X);
    assert_eq!(child_pose.scale, Vec3::new(1., 4., 2.));
    assert_eq!(scene.world.get::<Pose>(child)?.previous, child_local);
    assert!(
        scene
            .extracted_visual_position(child)
            .unwrap()
            .abs_diff_eq(500_000. * Vec3::Y, 0.2)
    );

    with_ray_source(&source, || scene.advance_current_pose(TICK))?;
    let fault = scene.luau_fault(owner).expect("invalid composed pose");
    assert!(fault.contains("world transform"), "{fault}");
    assert_eq!(local(&scene, parent), parent_pose);
    assert_eq!(local(&scene, child), child_pose);
    assert_eq!(scene.world.get::<Pose>(child)?.previous, child_pose);
    assert_eq!(scene.local_translation(owner), Some(Vec3::ZERO));
    scene.drain_script_outline_changes(|_, _| panic!("rejected callback changed an outline"));
    Ok(())
}

#[test]
fn discovered_and_assigned_transform_alias_conflict_rolls_back() -> Result<()> {
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    let target = scene.spawn(None, LocalTransform::default(), None, None)?;
    scene.allow_runtime_transform_writes(target)?;
    let fields = Instance::new(
        [Field {
            name: "target".into(),
            rule: Rule::Entity,
        }]
        .into(),
        vec![Value::Entity(Some("target".into()))],
    )
    .unwrap();
    scene.attach_luau_with_declared_properties(
        owner,
        "discovered transform alias",
        r#"
        return function()
            local hit = assert(physics.raycast3d({x=0,y=0,z=0}, {x=1,y=0,z=0}, 4).entity)
            hit.transform.translation = {x=2,y=0,z=0}
            entities.target.transform.scale = {x=3,y=3,z=3}
            return {{1,9,0,0}}
        end"#,
        0.,
        Some(fields),
    )?;
    scene.bind_script_entity_references(|name| (name == "target").then_some((target, true)))?;
    let source = TestWorld(Cell::new(Some(target)));
    with_ray_source(&source, || scene.advance_current_pose(TICK))?;
    let fault = scene
        .luau_fault(owner)
        .expect("conflicting transform aliases");
    assert!(fault.contains("same transform"), "{fault}");
    assert_eq!(scene.local_translation(owner), Some(Vec3::ZERO));
    assert_eq!(
        scene.world.get::<Pose>(target)?.current,
        LocalTransform::default()
    );
    Ok(())
}

#[test]
fn discovered_spawn_transform_permission_applies_to_the_live_generation() -> Result<()> {
    let mut scene = Runtime::default();
    let owner = scene.spawn(None, LocalTransform::default(), None, None)?;
    let node = |parent| PrefabSpawnNode {
        parent,
        local: LocalTransform::default(),
        visual: parent.map(|_| Visual::Cube),
        visual_transform: Default::default(),
        visible: true,
    };
    let recipe = |index| ScriptRecipes {
        transform_writable: vec![index],
        ..ScriptRecipes::default()
    };
    scene.set_prefab_spawn_capacity(2, 36);
    let error = scene
        .register_scripted_spawn_prefab(
            "crate",
            vec![node(None), node(Some(0))],
            36,
            Some(0),
            recipe(2),
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("invalid prefab runtime transform member")
    );
    scene.register_scripted_spawn_prefab(
        "crate",
        vec![node(None), node(Some(0))],
        36,
        Some(0),
        recipe(1),
    )?;
    scene.enable_prefab_spawn_for(owner, ["crate"])?;
    scene.attach_luau(
        owner,
        "discovered prefab",
        r#"
        local root, child, transform, pending
        local point = {x=7,y=0,z=0}
        return function(tick)
            if tick == 1 then
                root = assert(world.spawn("crate", {x=0,y=0,z=0}))
                assert(root:child(1) == nil)
            elseif tick == 2 then
                child = assert(root:child(1))
                transform = child.transform
                transform.translation = point
                assert(child:translation().x == 7)
            elseif tick == 3 then
                assert(child:translation().x == 7 and world.despawn(root))
            elseif tick == 4 then
                pending = assert(world.spawn("crate", {x=1,y=0,z=0}))
            elseif tick == 5 then
                assert(child:translation() == nil)
                local fresh = assert(pending:child(1))
                assert(fresh ~= child and fresh:translation().x == 0)
                fresh.transform.translation = point
            else
                transform.translation = point
            end
            return {}
        end"#,
        0.,
    )?;
    scene.advance_current_pose(2 * TICK)?;
    let events = scene.take_prefab_spawn_events();
    let [PrefabSpawnEvent::Spawned { entities, .. }] = events.as_slice() else {
        panic!("expected first prefab")
    };
    let first = entities[1];
    assert_eq!(scene.local_translation(first), Some(7. * Vec3::X));
    scene.advance_current_pose(3 * TICK)?;
    let events = scene.take_prefab_spawn_events();
    let [
        PrefabSpawnEvent::Retired { .. },
        PrefabSpawnEvent::Spawned { entities, .. },
    ] = events.as_slice()
    else {
        panic!("expected a replacement prefab")
    };
    assert_ne!(entities[1], first);
    assert_eq!(scene.local_translation(first), None);
    assert_eq!(scene.local_translation(entities[1]), Some(7. * Vec3::X));
    assert_eq!(scene.luau_fault(owner), None);
    scene.advance_current_pose(TICK)?;
    let fault = scene
        .luau_fault(owner)
        .expect("retired handle is unavailable");
    assert!(fault.contains("unavailable"), "{fault}");
    assert!(scene.allow_runtime_transform_writes(first).is_err());
    Ok(())
}
