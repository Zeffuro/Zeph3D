use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_4};

use super::*;
use zeph_render::CameraPerspective;

#[test]
fn goal_setup_places_posts_across_first_person_forward() -> Result<()> {
    check_forward(FIRST_PERSON_RIG, FRAC_PI_2, [1.0, 0.0], Appearance::Posts)
}

#[test]
fn goal_setup_places_posts_across_third_person_forward() -> Result<()> {
    check_forward(
        THIRD_PERSON_RIG,
        -FRAC_PI_4,
        [-FRAC_1_SQRT_2, -FRAC_1_SQRT_2],
        Appearance::Posts,
    )
}

#[test]
fn goal_setup_places_a_cube_on_the_same_forward_route() -> Result<()> {
    check_forward(THIRD_PERSON_RIG, -FRAC_PI_2, [-1.0, 0.0], Appearance::Cube)
}

fn check_forward(rig: &str, yaw: f32, [x, z]: [f32; 2], appearance: Appearance) -> Result<()> {
    let root = tempfile::tempdir()?;
    let manifest = root.path().join("project.json");
    install_goal_test_font(root.path())?;
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"title":"Goals","default_scene":"level",
            "scenes":[{"id":"level","title":"Level","projection":"perspective","background":[0,0,0],
                "geometry":{"type":"entities","entities":[
                    {"id":"floor","name":"Floor","visual":{"type":"cube"},
                     "transform":{"translation":[0,-1,0],"scale":[20,1,20]},
                     "components":[{"type":"zeph/box-collider-3d","version":1}]}
                ]}}]
        }))?,
    )?;
    let (document, session) = Document::load(&manifest)?;
    let mut editor = Box::new(Editor::from_session(session, root.path(), None));
    editor.document = Some(document);
    editor.invoke_action(rig, None)?;
    let scene = &editor.session.project().scenes[0];
    let mut character = scene.character().unwrap().clone();
    let actor = scene
        .entities()
        .unwrap()
        .entities
        .iter()
        .find(|e| e.id == character.actor)
        .unwrap();
    let feet = character.authored_feet(actor);
    let perspective = character.camera.look.perspective;
    let (mut camera, pivot) = character.authored_camera(perspective);
    let pivot = pivot.map(str::to_owned);
    camera.yaw = yaw;
    camera.look.pivot_offset[0] = 0.25;
    character.set_authored_camera(camera, pivot);
    if perspective == CameraPerspective::FirstPerson {
        assert_ne!(character.camera.yaw, yaw);
    }
    editor.apply_edit(EditCommand::SetCharacter {
        scene: "level".into(),
        character: Some(Box::new(character)),
    })?;
    let before = editor.session.manifest_json()?;
    editor.invoke_action(ADD_GOAL, None)?;
    let mut setup = editor.goal_setup.take().unwrap();
    setup.appearance = appearance;
    editor.apply_goal_setup(&setup)?;
    let goal = editor.entities.selected().unwrap().to_owned();
    let added = editor.session.manifest_json()?;
    editor.invoke_action(UNDO, None)?;
    assert_eq!(editor.session.manifest_json()?, before);
    editor.invoke_action(REDO, None)?;
    assert_eq!(editor.session.manifest_json()?, added);
    editor.save_project()?;
    drop(editor);
    let project = Project::load_manifest(&manifest)?;
    let world = project.scenes[0].entities().unwrap();
    let (position, _) = world.world_rigid_transform(&goal)?.unwrap();
    let expected = [feet.x + 3.0 * x, feet.y + 0.7, feet.z + 3.0 * z];
    for (a, b) in position.to_array().into_iter().zip(expected) {
        assert!(
            (a - b).abs() < 1e-5,
            "expected {expected:?}, got {position:?}"
        );
    }
    if matches!(appearance, Appearance::Posts) {
        for (name, side) in [("Left post", -1.0), ("Right post", 1.0)] {
            let post = world.entities.iter().find(|e| e.name == name).unwrap();
            let offset = world
                .world_transforms(&post.id)?
                .unwrap()
                .world
                .w_axis
                .truncate()
                - position;
            assert!(
                (offset.x + side * 0.6 * z).abs() < 1e-5
                    && (offset.z - side * 0.6 * x).abs() < 1e-5,
                "{offset:?}"
            );
        }
    }
    let player = drive_toward_goal(&project, Key::W)?;
    assert_eq!(
        player.gameplay_values().unwrap()["finish_status"],
        GameplayValue::Text("Finished! Pause to restart".into())
    );
    Ok(())
}
