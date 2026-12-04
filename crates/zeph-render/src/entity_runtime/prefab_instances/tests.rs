use std::time::Duration;

use glam::Vec3;
use zeph_scene::{
    LocalTransform, VisualTransform,
    prefab_spawn::{PrefabSpawnNode, ScriptRecipes, SpawnedAttachments},
};

use super::*;
use crate::Project;

#[test]
fn prefab_observer_drains_later_events_after_failed_enrollment_of_retired_branch() -> Result<()> {
    let project = Project::read_manifest(
        br#"{
          "version":1,"title":"Physics","default_scene":"room",
          "scenes":[{"id":"room","title":"Room","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"body","name":"Body","components":[
              {"type":"zeph/box-collider-3d","version":1},
              {"type":"zeph/rigid-body-3d","version":1}
            ]}]
          }}]
        }"#
        .as_slice(),
    )?;
    let definition = &project.scenes[0];
    let entity_scene = definition.entities().unwrap();
    let body = PhysicsRecipe::prepare(
        entity_scene,
        definition,
        project.collision_layers(),
        &project.gameplay_variables_for(Some(entity_scene)),
    )?
    .expect("body recipe");
    let mut observer = PrefabInstances::default();
    let mut runtime = Runtime::default();
    let owner = runtime.spawn(None, LocalTransform::default(), None, None)?;
    runtime.set_prefab_spawn_capacity(2, 72);
    for (name, physics) in [("body", Some(body)), ("marker", None)] {
        let external = observer.register(
            physics,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            vec![(0, Visual::Cube, Mat4::IDENTITY)],
        );
        runtime.register_spawn_prefab_with_attachments(
            name,
            vec![PrefabSpawnNode {
                parent: None,
                local: LocalTransform::default(),
                visual: Some(Visual::Cube),
                visual_transform: VisualTransform::default(),
                visible: true,
            }],
            36,
            external,
            ScriptRecipes::default(),
            SpawnedAttachments::default(),
        )?;
    }
    runtime.enable_prefab_spawn_for(owner, ["body", "marker"])?;
    runtime.attach_luau(
        owner,
        "observer",
        r#"
        local retired, survivor
        return function(tick)
            if tick == 1 then
                retired = assert(world.spawn("body", {x=-1,y=0,z=0}))
            elseif tick == 2 then
                assert(world.despawn(retired))
                survivor = assert(world.spawn("marker", {x=1,y=0,z=0}))
            elseif tick == 3 then
                assert(retired:translation() == nil and survivor:translation().x == 1)
            end
            return {}
        end
        "#,
        0.,
    )?;
    let timing = runtime.advance_current_pose(Duration::from_millis(34))?;
    assert_eq!(timing.time.tick, 2);
    assert_eq!(runtime.luau_fault(owner), None);

    let mut surfaces = MeshSurfaces::default();
    let mut skins = EntitySkins::new(false);
    let mut bone_trigger_poses = None;
    let error = observer
        .sync(
            &mut runtime,
            None,
            None,
            None,
            (&mut surfaces, &mut skins, &mut bone_trigger_poses),
        )
        .expect_err("body enrollment requires a physics world");
    assert_eq!(error.to_string(), "missing spawned 3D physics world");
    let members = observer.indexed_members().collect::<Vec<_>>();
    let &[(survivor, Visual::Cube, rest)] = members.as_slice() else {
        anyhow::bail!("expected the later marker to enroll, got {members:?}");
    };
    assert_eq!(rest, Mat4::IDENTITY);
    assert_eq!(runtime.local_translation(survivor), Some(Vec3::X));
    assert!(runtime.take_prefab_spawn_events().is_empty());
    runtime.advance_current_pose(Duration::from_millis(17))?;
    assert_eq!(runtime.luau_fault(owner), None);
    Ok(())
}
