use crate::editor::play;

use super::*;

#[test]
fn asset_placement_rejects_sprite_in_non_entity_and_source_coordinate_scenes() -> Result<()> {
    let scenes = [
        (
            json!({"geometry": {"type": "clear", "alternate": [0, 0, 0]}}),
            "authored entity scene",
        ),
        (
            json!({
                "source_mesh_coordinates": true,
                "geometry": {"type": "entities", "entities": [cube("anchor", [0.0; 3])]}
            }),
            "source mesh coordinates",
        ),
    ];
    for (scene, reason) in scenes {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path();
        let texture = AssetId::parse("texture/checker")?;
        let (document, session) = asset_placement_fixture(root, &texture, scene)?;
        let asset = sprite_asset(&document, texture);
        let mut editor = Editor::new(&egui::Context::default(), None, document, session, root);
        assert!(editor.sprite_placement_disabled().unwrap().contains(reason));
        assert_placement_rejected(&mut editor, &asset, reason)?;
    }
    Ok(())
}

#[test]
fn asset_placement_rejects_sprite_with_locked_tools_or_invalid_asset() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let texture = AssetId::parse("texture/checker")?;
    let (document, session) =
        asset_placement_fixture(root, &texture, perspective_scene(false, Vec::new()))?;
    let asset = sprite_asset(&document, texture);
    let mut editor = Editor::new(&egui::Context::default(), None, document, session, root);
    let mut foreign = asset.clone();
    foreign.project_root = root.join("other");
    assert_placement_rejected(&mut editor, &foreign, "asset from this project")?;
    let mut missing = asset.clone();
    missing.id = AssetId::parse("texture/missing")?;
    assert_placement_rejected(&mut editor, &missing, "texture/missing")?;

    editor.session.begin_transaction()?;
    assert_placement_rejected(&mut editor, &asset, "Finish the current edit")?;
    editor.session.cancel_transaction()?;
    editor.terrain_tools.enabled = true;
    assert!(editor.sprite_placement_disabled().is_none());
    editor.terrain_tools.enabled = false;
    editor.change_play(play::Command::Start)?;
    assert_placement_rejected(&mut editor, &asset, "Stop Play")?;
    editor.change_play(play::Command::Pause)?;
    assert_placement_rejected(&mut editor, &asset, "Stop Play")?;
    editor.change_play(play::Command::Stop)?;
    assert!(editor.sprite_placement_disabled().is_none());
    Ok(())
}

#[test]
fn asset_placement_rejects_sprite_at_the_streamed_limit_without_a_preview() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let texture = AssetId::parse("texture/checker")?;
    for hdr in [false, true] {
        let limit = zeph_rhi::MAX_VERTICES / 6;
        let entities = (0..limit - 1)
            .map(|index| {
                json!({"id":format!("sprite-{index}"),"name":"Sprite","visual":{
                    "type":"sprite","texture":texture,"size":[1,1]
                }})
            })
            .collect();
        let (document, session) =
            asset_placement_fixture(root, &texture, perspective_scene(hdr, entities))?;
        let asset = sprite_asset(&document, texture.clone());
        let mut editor = Editor::new(&egui::Context::default(), None, document, session, root);
        editor.place_asset_at_view(&asset)?;
        assert_placement_rejected(&mut editor, &asset, "vertex submission limit of 4096")?;
    }
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu viewport"]
fn asset_placement_accepts_sprite_in_a_live_dense_viewport() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let texture = AssetId::parse("texture/checker")?;
    let entities = (0..114)
        .map(|index| cube(&format!("cube-{index}"), [index as f32, 0.0, 0.0]))
        .collect();
    let (document, session) =
        asset_placement_fixture(root, &texture, perspective_scene(true, entities))?;
    let asset = sprite_asset(&document, texture);
    let ctx = egui::Context::default();
    let mut editor = Editor::new(
        &ctx,
        Some(benchmark_render_state()?),
        document,
        session,
        root,
    );
    editor.update_preview();
    ensure!(editor.preview_ready, "preview failed: {:?}", editor.error);
    assert!(
        editor
            .active_scene_renderer()
            .unwrap()
            .uses_indexed_entities()
    );
    assert!(editor.sprite_placement_disabled().is_none());
    editor.place_asset_at_view(&asset)?;
    let rect = drop_rect();
    let pointer = rect.center();
    assert!(drop_sprite(&mut editor, &ctx, asset, rect, pointer)?);
    editor.update_preview();
    ensure!(editor.preview_ready, "preview failed: {:?}", editor.error);
    assert!(
        editor
            .active_scene_renderer()
            .unwrap()
            .uses_indexed_entities()
    );
    let scene = scene_entities(&editor.session, "main").unwrap();
    assert_eq!(
        scene
            .entities
            .iter()
            .filter(|entity| matches!(entity.visual, Some(EntityVisual::Sprite { .. })))
            .count(),
        2
    );
    assert!(editor.session.can_undo());
    Ok(())
}

#[derive(Clone, Copy)]
enum WorldHit {
    Surface,
    Ground,
    Focus,
}

#[test]
#[ignore = "requires a native wgpu viewport"]
fn asset_placement_drops_sprite_3d_on_surface_ground_and_focus() -> Result<()> {
    let gpu = benchmark_render_state()?;
    for (hdr, hit) in [
        (false, WorldHit::Surface),
        (true, WorldHit::Surface),
        (false, WorldHit::Ground),
        (true, WorldHit::Focus),
    ] {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path();
        let texture = AssetId::parse("texture/checker")?;
        let anchor = match hit {
            WorldHit::Surface => vec![cube("anchor", [0.0, 0.0, 0.9])],
            WorldHit::Ground => Vec::new(),
            WorldHit::Focus => vec![cube("anchor", [0.0, 1.0, -3.0])],
        };
        let (document, session) =
            asset_placement_fixture(root, &texture, perspective_scene(hdr, anchor))?;
        let asset = sprite_asset(&document, texture);
        let ctx = egui::Context::default();
        let mut editor = Editor::new(&ctx, Some(gpu.clone()), document, session, root);
        match hit {
            WorldHit::Surface => {}
            WorldHit::Ground => editor.navigate(CameraCommand::Orbit {
                yaw: 0.35,
                pitch: -0.45,
            })?,
            WorldHit::Focus => {
                editor.refresh_entities(Some("anchor"));
                editor.navigate(CameraCommand::FrameSelection)?;
            }
        }
        editor.update_preview();
        ensure!(editor.preview_ready, "preview failed: {:?}", editor.error);
        let rect = drop_rect();
        let pointer = match hit {
            WorldHit::Surface => rect.center() + egui::vec2(12.0, 10.0),
            WorldHit::Ground => rect.center() + egui::vec2(34.0, 50.0),
            WorldHit::Focus => rect.right_top() + egui::vec2(-8.0, 8.0),
        };
        let point = expected_world_hit(&editor, hit, rect, pointer)?;
        assert!(point[2].abs() > 0.1, "{point:?}");
        let before = editor.session.manifest_json()?;
        assert!(drop_sprite(
            &mut editor,
            &ctx,
            asset.clone(),
            rect,
            pointer
        )?);
        let placed = scene_entities(&editor.session, "main")
            .unwrap()
            .entities
            .last()
            .context("dropped Sprite")?;
        assert_eq!(placed.transform.translation, point);
        assert_eq!(placed.parent, None);
        assert_eq!(placed.visual, Some(visual(&asset)));
        assert_eq!(editor.entities.selected(), Some(placed.id.as_str()));
        let after = editor.session.manifest_json()?;
        editor.apply_edit(EditCommand::Undo {})?;
        assert!(!editor.session.can_undo());
        assert_eq!(editor.session.manifest_json()?, before);
        editor.apply_edit(EditCommand::Redo {})?;
        assert_eq!(editor.session.manifest_json()?, after);
    }
    Ok(())
}

fn expected_world_hit(
    editor: &Editor,
    hit: WorldHit,
    rect: egui::Rect,
    pointer: egui::Pos2,
) -> Result<[f32; 3]> {
    let preview = editor.preview.as_ref().unwrap();
    let cursor = render_pixel(rect, pointer).context("pointer in viewport")?;
    let frame = preview
        .authored_pick_frame()
        .context("authored pick frame")?;
    let surface = frame.surface_hit(cursor);
    let view = gizmo::View::new(rect, frame.view().clip_from_world());
    let ground = view
        .ground_hit(pointer)
        .filter(|&point| frame.view().project(point).is_some());
    match hit {
        WorldHit::Surface => surface.context("pointer over cube surface"),
        WorldHit::Ground => {
            assert!(surface.is_none());
            ground.context("pointer over ground")
        }
        WorldHit::Focus => {
            assert!(surface.is_none() && ground.is_none());
            view.focus_plane_hit(pointer, editor.editor_camera().unwrap().target())
                .context("pointer over camera focus plane")
        }
    }
}

fn drop_rect() -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(16.0, 20.0), egui::vec2(480.0, 300.0))
}

fn drop_sprite(
    editor: &mut Editor,
    ctx: &egui::Context,
    asset: DraggedAsset,
    rect: egui::Rect,
    pointer: egui::Pos2,
) -> Result<bool> {
    let button = |pressed| egui::Event::PointerButton {
        pos: pointer,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let frame = |editor: &mut Editor, events| -> Result<bool> {
        let mut interaction = Ok(false);
        let _ = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect.expand(15.0)),
                events,
                ..Default::default()
            },
            |ui| {
                let response = ui.interact(
                    rect,
                    egui::Id::new("sprite-drop"),
                    egui::Sense::click_and_drag(),
                );
                interaction = editor.interact_asset_drop(ui, &response);
            },
        );
        interaction
    };
    frame(editor, Vec::new())?;
    egui::DragAndDrop::set_payload(ctx, asset);
    let revision = editor.session.revision();
    frame(
        editor,
        vec![egui::Event::PointerMoved(pointer), button(true)],
    )?;
    assert_eq!(editor.session.revision(), revision);
    frame(editor, vec![button(false)])
}

fn perspective_scene(hdr: bool, entities: Vec<Value>) -> Value {
    json!({
        "projection": "perspective",
        "hdr": hdr.then(|| json!({})),
        "geometry": {"type": "entities", "entities": entities}
    })
}

fn cube(id: &str, position: [f32; 3]) -> Value {
    json!({
        "id": id, "name": id, "visual": {"type": "cube"},
        "transform": {"translation": position}
    })
}

fn sprite_asset(document: &Document, id: AssetId) -> DraggedAsset {
    DraggedAsset {
        id,
        kind: BrowserKind::Texture,
        project_root: document.root().to_owned(),
    }
}

fn assert_placement_rejected(
    editor: &mut Editor,
    asset: &DraggedAsset,
    reason: &str,
) -> Result<()> {
    let before = editor.session.manifest_json()?;
    let revision = editor.session.revision();
    let history = (editor.session.can_undo(), editor.session.can_redo());
    let selection = editor.entities.selected().map(str::to_owned);
    let error = editor.place_asset_at_view(asset).unwrap_err();
    assert!(format!("{error:#}").contains(reason), "{error:#}");
    assert_eq!(editor.session.revision(), revision);
    assert_eq!(editor.session.manifest_json()?, before);
    assert_eq!(
        (editor.session.can_undo(), editor.session.can_redo()),
        history
    );
    assert_eq!(editor.entities.selected(), selection.as_deref());
    Ok(())
}
