use glam::{Vec2, Vec3};
use zeph_render::components::PointerArea;

use super::{EditCommand, EditSession, Event, Key, Replay, SCENE, position, scene_entities};

#[test]
fn pointer_area_picker_authors_an_invisible_prefab_child_with_history() -> anyhow::Result<()> {
    let mut replay = Replay::from_manifest(
        br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "prefabs":{"piece":{"version":1,"entities":[{"id":"part","name":"Part"}]}},
            "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
                "geometry":{"type":"entities","entities":[{"id":"kit","name":"Kit"}],
                    "prefab_instances":[{"anchor":"kit","prefab":"piece"}]}}]
        }"#,
    )?;
    let scene = scene_entities(&replay.editor.session, SCENE)
        .unwrap()
        .clone();
    let part = &scene.entities[1].id;
    assert!(
        replay
            .editor
            .entities
            .select_entity(SCENE, &scene, Some(part), false)
    );
    let before = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    assert!(!replay.editor.entity_guide_requested());

    replay.click("Add Component");
    let rows = replay.draw(vec![Event::Text("gameplay pointer area".to_owned())]);
    assert!(position(&rows, "Pointer Area").is_some());
    replay.press(Key::Enter);
    assert_eq!(replay.editor.session.revision(), revision + 1);
    let box_manifest = replay.editor.session.manifest_json()?;
    let pointer_area = |session: &EditSession| {
        scene_entities(session, SCENE).unwrap().entities[1]
            .components
            .pointer_area()
    };
    assert_eq!(
        pointer_area(&replay.editor.session),
        Some(PointerArea::Box {
            half_size: Vec3::splat(0.5),
        })
    );
    assert!(replay.editor.entity_guide_requested());
    let inspector = replay.draw(vec![]);
    for label in ["Width", "Height", "Depth"] {
        assert!(position(&inspector, label).is_some());
    }

    replay.click("Planar (XY rectangle)");
    assert_eq!(replay.editor.session.revision(), revision + 2);
    let planar_manifest = replay.editor.session.manifest_json()?;
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, box_manifest);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, before);
    assert!(!replay.editor.entity_guide_requested());
    replay.editor.apply_edit(EditCommand::Redo {})?;
    replay.editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, planar_manifest);

    let reopened = EditSession::read_manifest(planar_manifest.as_slice())?;
    assert_eq!(
        pointer_area(&reopened),
        Some(PointerArea::Rectangle {
            half_size: Vec2::splat(0.5),
        })
    );
    Ok(())
}
