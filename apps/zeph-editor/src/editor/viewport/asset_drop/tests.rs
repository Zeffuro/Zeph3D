use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::ensure;
use zeph_asset::AssetId;

use super::*;
use crate::{editor::document::Document, viewport_test::benchmark_render_state};

#[test]
#[ignore = "requires a native wgpu viewport"]
fn prefab_drop_places_the_linked_anchor_at_the_preview_point() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().join("project");
    fs::create_dir(&root)?;
    let manifest = root.join("project.json");
    fs::write(&manifest, br#"{
        "version":1,"title":"Prefab placement","default_scene":"main",
        "prefabs":{"display":{"version":1,"entities":[{"id":"model","name":"Model","visual":{"type":"cube"}}]}},
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[{"id":"ground","name":"Ground",
        "transform":{"scale":[8,0.5,8]},"visual":{"type":"cube"}}]}}]
    }"#)?;
    let (document, session) = Document::load(&manifest)?;
    let project_root = document.root().to_path_buf();
    let ctx = egui::Context::default();
    let mut editor = Editor::new(
        &ctx,
        Some(benchmark_render_state()?),
        document,
        session,
        &root,
    );
    editor.update_preview();
    ensure!(editor.preview_ready, "preview failed: {:?}", editor.error);
    let rect = egui::Rect::from_min_size(egui::pos2(16.0, 20.0), egui::vec2(480.0, 300.0));
    let pointer = rect.center() + egui::vec2(40.0, 12.0);
    let button = |pressed| egui::Event::PointerButton {
        pos: pointer,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let frame = |editor: &mut Editor, events| -> Result<egui::FullOutput> {
        let mut interaction = Ok(false);
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect.expand(15.0)),
                events,
                ..Default::default()
            },
            |ui| {
                let response = ui.interact(
                    rect,
                    egui::Id::new("prefab-placement"),
                    egui::Sense::click_and_drag(),
                );
                interaction = editor.interact_prefab_drop(ui, &response);
            },
        );
        interaction?;
        Ok(output)
    };
    frame(&mut editor, Vec::new())?;
    egui::DragAndDrop::set_payload(
        &ctx,
        DraggedPrefab {
            id: "display".into(),
            project_root,
        },
    );
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(pointer), button(true)],
    )?;
    let hover = frame(&mut editor, Vec::new())?;
    assert!(hover.shapes.iter().any(
        |entry| matches!(&entry.shape, egui::Shape::Text(text) if text.galley.text() == "display")
    ));
    let (shown_at, _) = editor
        .asset_drop_position(rect, pointer)
        .context("Placement preview point")?;
    assert!(!editor.session.can_undo());
    frame(&mut editor, vec![button(false)])?;
    let scene = scene_entities(&editor.session, "main").unwrap();
    let [instance] = scene.prefab_instances.as_slice() else {
        anyhow::bail!("Expected one linked instance");
    };
    assert_eq!(editor.entities.selected(), Some(instance.anchor.as_str()));
    assert_eq!(instance.prefab, "display");
    assert_eq!(
        scene
            .world_transforms(&instance.anchor)?
            .unwrap()
            .world
            .w_axis
            .truncate()
            .to_array(),
        shown_at
    );
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(
        scene_entities(&editor.session, "main")
            .unwrap()
            .prefab_instances
            .is_empty()
    );
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn asset_placement_from_assets_toolbar_selects_the_entity_and_undoes() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().join("project");
    let asset = AssetId::parse("mesh/beacon")?;
    let path = Path::new("assets").join(asset.relative_path());
    let showcase = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    fs::create_dir_all(root.join(path.parent().unwrap()))?;
    fs::copy(showcase.join(&path), root.join(&path))?;
    let manifest = root.join("project.json");
    fs::write(
        &manifest,
        br#"{
        "version":1,"title":"Add asset","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[]}}]
    }"#,
    )?;
    let (document, session) = Document::load(&manifest)?;
    let ctx = egui::Context::default();
    let mut editor = Editor::new(&ctx, None, document, session, &root);
    let deadline = Instant::now() + Duration::from_secs(5);
    while editor.assets.is_busy() {
        editor.assets.poll();
        ensure!(Instant::now() < deadline, "Assets index did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    editor.assets.select(Some(path))?;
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
            |ui| editor.assets_panel(ui),
        )
    };
    let output = frame(&mut editor, Vec::new());
    let center = output
        .shapes
        .iter()
        .find_map(|entry| match &entry.shape {
            egui::Shape::Text(text) if text.galley.text() == "Add to scene" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .context("Add to scene toolbar button")?;
    let target = editor
        .editor_camera()
        .map_or([0.0; 3], |camera| camera.target());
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
    let scene = scene_entities(&editor.session, "main").unwrap();
    assert_eq!(scene.entities.len(), 1, "{:?}", editor.error);
    let placed = &scene.entities[0];
    assert_eq!(editor.entities.selected(), Some(placed.id.as_str()));
    assert_eq!(placed.transform.translation, target);
    assert!(matches!(&placed.visual, Some(EntityVisual::Mesh { asset: id, .. }) if *id == asset));
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(!editor.session.can_undo());
    assert!(
        scene_entities(&editor.session, "main")
            .unwrap()
            .entities
            .is_empty()
    );
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu viewport"]
fn asset_placement_previews_and_drops_on_the_same_surface() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let manifest = root.join("project.json");
    fs::write(
        &manifest,
        br#"{
        "version":1,"title":"Drop preview","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[{"id":"ground","name":"Ground",
        "transform":{"scale":[8,0.5,8]},"visual":{"type":"cube"}}]}}]
    }"#,
    )?;
    let asset = AssetId::parse("mesh/beacon")?;
    let path = Path::new("assets").join(asset.relative_path());
    let showcase = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    fs::create_dir_all(root.join(path.parent().unwrap()))?;
    fs::copy(showcase.join(&path), root.join(path))?;
    let (document, session) = Document::load(&manifest)?;
    let project_root = document.root().to_path_buf();
    let context = egui::Context::default();
    let gpu = benchmark_render_state()?;
    let mut editor = Editor::new(&context, Some(gpu), document, session, &project_root);
    editor.update_preview();
    ensure!(editor.preview_ready, "preview failed: {:?}", editor.error);
    let rect = egui::Rect::from_min_size(egui::pos2(16.0, 20.0), egui::vec2(480.0, 300.0));
    let pointer = rect.center() + egui::vec2(24.0, 8.0);
    let button = |pressed| egui::Event::PointerButton {
        pos: pointer,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let frame = |editor: &mut Editor, events| -> Result<egui::FullOutput> {
        let mut interaction = Ok(false);
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(rect.expand(15.0)),
                events,
                ..Default::default()
            },
            |ui| {
                let response = ui.interact(
                    rect,
                    egui::Id::new("placement"),
                    egui::Sense::click_and_drag(),
                );
                interaction = editor.interact_asset_drop(ui, &response);
            },
        );
        interaction?;
        Ok(output)
    };
    frame(&mut editor, vec![])?;
    egui::DragAndDrop::set_payload(
        &context,
        DraggedAsset {
            id: asset.clone(),
            kind: BrowserKind::Mesh,
            project_root,
        },
    );
    frame(
        &mut editor,
        vec![egui::Event::PointerMoved(pointer), button(true)],
    )?;
    let has_silhouette = |output: &egui::FullOutput| {
        output
            .shapes
            .iter()
            .any(|entry| matches!(&entry.shape, egui::Shape::Mesh(mesh) if mesh.indices.len() >= 3))
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let output = frame(&mut editor, vec![])?;
        if has_silhouette(&output) {
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "placement silhouette was not painted"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let (shown_at, _) = editor.asset_drop_position(rect, pointer).unwrap();
    assert!(!editor.session.is_dirty() && !editor.session.can_undo());
    assert!(
        has_silhouette(&frame(&mut editor, vec![button(false)])?),
        "the release frame still displays the pre-commit scene"
    );
    editor.update_preview();
    assert!(editor.preview_ready && !editor.preview_pending);
    assert!(!has_silhouette(&frame(&mut editor, vec![])?));
    let scene = scene_entities(&editor.session, &editor.selected).unwrap();
    assert_eq!(scene.entities.len(), 2);
    let placed = &scene.entities[1];
    assert_eq!(placed.transform.translation, shown_at);
    assert!(matches!(&placed.visual, Some(EntityVisual::Mesh { asset: id, .. }) if *id == asset));
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(!editor.session.can_undo());
    assert_eq!(
        scene_entities(&editor.session, &editor.selected)
            .unwrap()
            .entities
            .len(),
        1
    );
    Ok(())
}
