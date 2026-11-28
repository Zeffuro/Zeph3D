use std::{fs, path::Path};

use zeph_asset::AssetId;
use zeph_render::{EntityTransform, EntityVisual};

use super::*;
use crate::editor::Document;

#[test]
fn save_prefab_from_imported_branch_and_share_instance_edits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("project");
    let path = Path::new("assets").join(AssetId::parse("mesh/beacon")?.relative_path());
    let showcase = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    fs::create_dir_all(root.join(path.parent().unwrap()))?;
    fs::copy(showcase.join(&path), root.join(&path))?;
    let manifest = root.join("project.json");
    fs::write(&manifest, br#"{
        "version":1,"title":"Prefab example","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[
            {"id":"source","name":"Imported Beacon","transform":{"translation":[4,2,1],"scale":[2,1,1]},
            "visual":{"type":"mesh","asset":"mesh/beacon"}},
            {"id":"marker","name":"Marker","parent":"source","transform":{"translation":[0,1,0]}}
        ]}}]
    }"#)?;
    let (document, session) = Document::load(&manifest)?;
    let ctx = egui::Context::default();
    let mut editor = Editor::new(&ctx, None, document, session, &root);
    editor.open_prefab_capture(vec!["source".into()])?;
    let frame = |editor: &mut Editor, events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(740.0, 420.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                editor.show_prefab_capture(ui.ctx());
            },
        )
    };
    frame(&mut editor, Vec::new());
    let output = frame(&mut editor, Vec::new());
    let center = output
        .shapes
        .iter()
        .find_map(|entry| match &entry.shape {
            egui::Shape::Text(text) if text.galley.text() == "Save prefab" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .context("Save prefab dialog button")?;
    for pressed in [true, false] {
        frame(
            &mut editor,
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let prefab = "imported-beacon";
    assert_eq!(editor.selected_prefab(), Some(prefab));
    let definition = &editor.session.prefabs()[prefab];
    assert_eq!(definition.entities[0].transform.translation, [0.0; 3]);
    assert_eq!(definition.entities[0].transform.scale, [2.0, 1.0, 1.0]);
    assert_eq!(
        definition.entities[1].transform.translation,
        [0.0, 1.0, 0.0]
    );
    assert!(
        matches!(&definition.entities[0].visual, Some(EntityVisual::Mesh { asset, .. }) if asset.as_str() == "mesh/beacon")
    );
    let source_scene = scene_entities(&editor.session, "main").unwrap();
    assert_eq!(
        source_scene.entities[0].transform.translation,
        [4.0, 2.0, 1.0]
    );

    let library = |editor: &mut Editor, events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(740.0, 420.0),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.prefab_library(ui, true),
        )
    };
    library(&mut editor, Vec::new());
    let output = library(&mut editor, Vec::new());
    let row = output
        .shapes
        .iter()
        .find_map(|entry| match &entry.shape {
            egui::Shape::Text(text) if text.galley.text() == prefab => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .context("Captured prefab row in library")?;
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    library(
        &mut editor,
        vec![egui::Event::PointerMoved(row), press(row, true)],
    );
    let cursor = row + egui::vec2(40.0, 5.0);
    library(&mut editor, vec![egui::Event::PointerMoved(cursor)]);
    let drag = egui::DragAndDrop::payload::<DraggedPrefab>(&ctx).context("Prefab drag payload")?;
    assert_eq!(drag.id, prefab);
    assert_eq!(drag.project_root, editor.document.as_ref().unwrap().root());
    library(&mut editor, vec![press(cursor, false)]);

    for (instance, x) in [("left", -1.5), ("right", 1.5)] {
        editor.apply_edit(EditCommand::InstantiatePrefab {
            scene: "main".into(),
            prefab: prefab.into(),
            instance: instance.into(),
            parent: None,
            transform: EntityTransform {
                translation: [x, 0.0, 0.0],
                ..Default::default()
            },
        })?;
    }
    fn member(editor: &Editor, anchor: &str) -> (String, EntityTransform) {
        let scene = scene_entities(&editor.session, "main").unwrap();
        let row = scene
            .entities
            .iter()
            .find(|row| {
                scene
                    .prefab_member(&row.id)
                    .is_some_and(|known| known.anchor == anchor && known.source == "source")
            })
            .unwrap();
        (row.id.clone(), row.transform)
    }
    let (left, mut left_transform) = member(&editor, "left");
    left_transform.translation[1] = 0.35;
    editor.apply_edit(EditCommand::SetEntityTransform {
        scene: "main".into(),
        entity: left,
        transform: left_transform,
    })?;
    let (right, mut right_transform) = member(&editor, "right");
    right_transform.translation[1] = 0.75;
    right_transform.scale[1] = 1.5;
    editor.apply_edit(EditCommand::SetEntityTransform {
        scene: "main".into(),
        entity: right,
        transform: right_transform,
    })?;
    editor.apply_edit(EditCommand::ApplyPrefabOverrides {
        scene: "main".into(),
        instance: "right".into(),
    })?;
    let left = member(&editor, "left").1;
    let right = member(&editor, "right").1;
    assert_eq!(left.translation[1], 0.35);
    assert_eq!(right.translation[1], 0.75);
    assert_eq!(left.scale[1], 1.5);
    let saved = editor.session.manifest_json()?;
    fs::write(&manifest, &saved)?;
    let (_, reopened) = Document::load(&manifest)?;
    assert_eq!(reopened.manifest_json()?, saved);
    Ok(())
}
