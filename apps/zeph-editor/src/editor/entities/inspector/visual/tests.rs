use std::{path::Path, sync::Arc};

use anyhow::Result;
use zeph_render::EntityScene;

use super::*;
use crate::editor::{
    assets::{AssetBrowser, DraggedAsset},
    entities::EntityEditor,
};

#[test]
fn visual_preview_and_asset_field_validate_the_same_drop() -> Result<()> {
    let scene: EntityScene =
        serde_json::from_str(r#"{"entities":[{"id":"target","name":"Target"}]}"#)?;
    let mut editor = EntityEditor::default();
    editor.ensure_scene("main", &scene);
    let selected = ["target".to_owned()];
    let selection =
        SelectionView::new("main", &scene, &scene.entities[0], &editor.tree, &selected).unwrap();
    let root = Path::new("game");
    let mesh = AssetId::parse("mesh/beacon")?;
    let custom_mesh = AssetId::parse("props/beacon")?;
    let meshes = Arc::from([mesh.clone(), custom_mesh.clone()]);
    let directory = tempfile::tempdir()?;
    let browser = AssetBrowser::new(directory.path());
    let mut inspector = VisualInspector::default();
    let context = egui::Context::default();
    let mut draw = |events, editable: bool, show_preview: bool| {
        let mut positions = [None; 2];
        let mut choice = None;
        let _ = context.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.add_enabled_ui(editable, |ui| {
                        let preview = ui.next_auto_id();
                        let field = ui.make_persistent_id(egui::IdSalt::new("visual"));
                        let assets = InspectorAssets {
                            project: None,
                            project_root: Some(root),
                            meshes: &meshes,
                            textures: None,
                            previews: show_preview.then_some(&browser),
                            scripts: None,
                            plugins: None,
                            script_details: None,
                            materials: &Default::default(),
                            animation: None,
                            extensions: None,
                        };
                        choice = inspector.choose_visual(ui, &selection, &assets, egui::Id::NULL);
                        positions = [show_preview.then_some(preview), Some(field)].map(|id| {
                            id.and_then(|id| ui.ctx().read_response(id))
                                .map(|response| response.rect.center())
                        });
                    });
                });
            },
        );
        (positions, choice)
    };

    let unknown = AssetId::parse("mesh/missing")?;
    for (target, show_preview, editable, project, kind, id, accepted) in [
        (0, true, true, "game", BrowserKind::Mesh, &mesh, true),
        (1, true, true, "game", BrowserKind::Mesh, &mesh, true),
        (1, false, true, "game", BrowserKind::Mesh, &mesh, true),
        (
            1,
            false,
            true,
            "game",
            BrowserKind::Mesh,
            &custom_mesh,
            true,
        ),
        (0, true, true, "other", BrowserKind::Mesh, &mesh, false),
        (0, true, true, "game", BrowserKind::Texture, &mesh, false),
        (0, true, true, "game", BrowserKind::Mesh, &unknown, false),
        (0, true, false, "game", BrowserKind::Mesh, &mesh, false),
    ] {
        let (positions, _) = draw(Vec::new(), editable, show_preview);
        let position = positions[target].expect("visible drop target");
        let origin = position + egui::vec2(0.0, 170.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(
            vec![egui::Event::PointerMoved(origin), button(origin, true)],
            editable,
            show_preview,
        );
        egui::DragAndDrop::set_payload(
            &context,
            DraggedAsset {
                id: id.clone(),
                project_root: Path::new(project).into(),
                kind,
            },
        );
        let (_, choice) = draw(
            vec![egui::Event::PointerMoved(position), button(position, false)],
            editable,
            show_preview,
        );
        assert_eq!(
            choice,
            accepted.then(|| Some(EntityVisual::Mesh {
                asset: id.clone(),
                material: None,
            }))
        );
    }
    Ok(())
}

#[test]
fn assigning_a_mesh_to_a_mixed_selection_preserves_existing_material_overrides() -> Result<()> {
    let scene: EntityScene = serde_json::from_str(
        r#"{"entities":[
        {"id":"painted","name":"Painted","visual":{"type":"mesh","asset":"mesh/beacon","material":"gold"}},
        {"id":"target","name":"Target","visual":{"type":"cube"}}
    ]}"#,
    )?;
    let mut editor = EntityEditor::default();
    editor.ensure_scene("main", &scene);
    let selected = ["painted".to_owned(), "target".to_owned()];
    let selection =
        SelectionView::new("main", &scene, &scene.entities[0], &editor.tree, &selected).unwrap();
    let visual = Some(EntityVisual::Mesh {
        asset: AssetId::parse("mesh/beacon")?,
        material: None,
    });
    let Some(InspectorEdit::Apply(EditCommand::SetEntityProperty {
        entities, property, ..
    })) = assign_visual(&selection, visual.clone())
    else {
        panic!("expected a mesh assignment")
    };
    assert_eq!(entities, ["target"]);
    assert!(matches!(property, EntityPropertyEdit::Visual { value } if value == visual));
    let painted = SelectionView::new(
        "main",
        &scene,
        &scene.entities[0],
        &editor.tree,
        &selected[..1],
    )
    .unwrap();
    assert!(assign_visual(&painted, visual).is_none());
    Ok(())
}

#[test]
fn choosing_one_texture_for_two_sprites_preserves_each_size() -> Result<()> {
    let scene: EntityScene = serde_json::from_str(
        r#"{"entities":[
            {"id":"left","name":"Left","visual":{
                "type":"sprite","texture":"texture/first","size":[2.0,3.0],"facing":"face_camera_upright"}},
            {"id":"right","name":"Right","visual":{
                "type":"sprite","texture":"texture/second","size":[4.0,5.0]}}
        ]}"#,
    )?;
    let mut editor = EntityEditor::default();
    editor.ensure_scene("main", &scene);
    let selected = ["left".to_owned(), "right".to_owned()];
    let selection =
        SelectionView::new("main", &scene, &scene.entities[0], &editor.tree, &selected).unwrap();
    let replacement = AssetId::parse("texture/replacement")?;
    let Some(InspectorEdit::ApplyVisuals(commands)) = sprite_texture_edit(&selection, &replacement)
    else {
        panic!("expected a single batch for both sprites");
    };
    assert_eq!(commands.len(), 2);
    let expected = [
        ([2.0, 3.0], SpriteFacing::FaceCameraUpright),
        ([4.0, 5.0], SpriteFacing::Fixed),
    ];
    for (command, (entity, (expected_size, expected_facing))) in
        commands.into_iter().zip(selected.iter().zip(expected))
    {
        let EditCommand::SetEntityProperty {
            scene,
            entities,
            property:
                EntityPropertyEdit::Visual {
                    value:
                        Some(EntityVisual::Sprite {
                            texture,
                            size,
                            facing,
                        }),
                },
        } = command
        else {
            panic!("expected an entity sprite visual edit");
        };
        assert_eq!(scene, "main");
        assert_eq!(entities.as_slice(), std::slice::from_ref(entity));
        assert_eq!(texture, replacement);
        assert_eq!(size, expected_size);
        assert_eq!(facing, expected_facing);
    }
    Ok(())
}
