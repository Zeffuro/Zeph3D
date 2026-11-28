use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, ensure};
use eframe::App;
use egui::{Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};
use zeph_asset::AssetId;
use zeph_render::{EntityVisual, editing::EditCommand};

use super::{Document, EditorApp, Panel, Result, egui};
use crate::{
    editor::{scene_entities, viewport::render_pixel},
    viewport_test::benchmark_render_state,
};

const PREFAB: &str = "dock-drag-cube";

#[derive(Debug)]
enum Gesture {
    Separate,
    ReleaseWithMotion,
    OneFrame,
}

#[test]
#[ignore = "requires a native wgpu viewport"]
fn prefab_drag_from_dock_to_viewport() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let manifest = fixture.path().join("project.json");
    fs::write(
        &manifest,
        br#"{
        "version":1,"title":"Prefab placement","default_scene":"main",
        "prefabs":{"dock-drag-cube":{"version":1,"entities":[{"id":"model","name":"Model","visual":{"type":"cube"}}]}},
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[{"id":"ground","name":"Ground",
        "transform":{"scale":[8,0.5,8]},"visual":{"type":"cube"}}]}}]
    }"#,
    )?;
    let render_state = benchmark_render_state()?;
    for gesture in [
        Gesture::Separate,
        Gesture::ReleaseWithMotion,
        Gesture::OneFrame,
    ] {
        let (document, session) = Document::load(&manifest)?;
        let ctx = egui::Context::default();
        let mut app = EditorApp::new(
            &ctx,
            Some(render_state.clone()),
            document,
            session,
            fixture.path(),
            super::recents::RecentProjects::load(None),
        );
        app.activate_panel(Panel::Prefabs)?;
        assert!(app.layout.panel_active(Panel::Viewport));

        let mut run = runner(&ctx);
        run(&mut app, vec![]);
        let output = run(&mut app, vec![]);
        let row = dock_row(&output, PREFAB)?;
        let image = viewport_image(&app, &output)?;
        let target = image.center() + vec2(25.0, 15.0);
        let target_pixel = render_pixel(image, target).context("Drop point inside viewport")?;
        let press = || pointer_button(row, true);
        let release = || pointer_button(target, false);
        let move_to_target = || Event::PointerMoved(target);
        run(&mut app, vec![Event::PointerMoved(row)]);
        if matches!(gesture, Gesture::OneFrame) {
            run(
                &mut app,
                vec![pointer_button(row, true), pointer_button(row, false)],
            );
            assert!(!app.editor.session.can_undo());
        }
        let pick_rect = match gesture {
            Gesture::Separate => {
                run(&mut app, vec![press()]);
                run(&mut app, vec![Event::PointerMoved(row + vec2(20.0, 0.0))]);
                let hovered = run(&mut app, vec![move_to_target()]);
                let clip_rect = placement_guide_rect(&hovered, image)
                    .context("Prefab placement guide under held drag")?;
                assert!(!app.editor.session.can_undo());
                clip_rect
            }
            Gesture::ReleaseWithMotion => {
                run(&mut app, vec![press()]);
                image
            }
            Gesture::OneFrame => image,
        };
        let pick_frame = app
            .editor
            .preview
            .as_ref()
            .and_then(|preview| preview.authored_pick_frame())
            .context("Viewport pick frame")?;
        let projection = pick_frame.view();
        let pick_pixel = render_pixel(pick_rect, target).context("Drop point inside guide")?;
        let expected = pick_frame
            .surface_hit(pick_pixel)
            .context("Ground beneath the drop point")?;
        let release_events = match gesture {
            Gesture::Separate => vec![release()],
            Gesture::ReleaseWithMotion => vec![move_to_target(), release()],
            Gesture::OneFrame => vec![press(), move_to_target(), release()],
        };
        run(&mut app, release_events);
        run(&mut app, vec![]);

        let editor = &mut app.editor;
        let scene = scene_entities(&editor.session, "main").unwrap();
        let [instance] = scene.prefab_instances.as_slice() else {
            anyhow::bail!(
                "Expected one linked instance for {gesture:?}, got {:?}; editor error: {:?}",
                scene.prefab_instances,
                editor.error
            );
        };
        assert_eq!(instance.prefab, PREFAB);
        assert_eq!(editor.entities.selected(), Some(instance.anchor.as_str()));
        let placed = scene
            .world_transforms(&instance.anchor)?
            .context("Placed prefab transform")?
            .world
            .w_axis
            .truncate()
            .to_array();
        assert!(
            (placed[1] - expected[1]).abs() < 0.01,
            "{gesture:?}: anchor {placed:?}, surface {expected:?}",
        );
        let placed_pixel = projection
            .project(placed)
            .context("Projected prefab anchor")?;
        let extent = projection.extent();
        let screen_offset = vec2(
            (placed_pixel[0] - target_pixel[0]) as f32 * image.width() / extent.width as f32,
            (placed_pixel[1] - target_pixel[1]) as f32 * image.height() / extent.height as f32,
        );
        // The image paint rectangle is snapped to pixels.
        assert!(screen_offset.length() < 1.0, "{screen_offset:?}");
        editor.apply_edit(EditCommand::Undo {})?;
        assert!(!editor.session.can_undo());
        assert!(!editor.session.is_dirty());
        assert!(
            scene_entities(&editor.session, "main")
                .unwrap()
                .prefab_instances
                .is_empty()
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu viewport"]
fn asset_drag_from_dock_to_viewport() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let asset = AssetId::parse("mesh/beacon")?;
    let path = Path::new("assets").join(asset.relative_path());
    fs::create_dir_all(root.join(path.parent().unwrap()))?;
    fs::write(
        root.join(&path),
        include_bytes!("../../../../../projects/showcase/assets/mesh/beacon.zasset"),
    )?;
    let manifest = root.join("project.json");
    fs::write(
        &manifest,
        br#"{
        "version":1,"title":"Asset placement","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
        "geometry":{"type":"entities","entities":[{"id":"ground","name":"Ground",
        "transform":{"scale":[8,0.5,8]},"visual":{"type":"cube"}}]}}]
    }"#,
    )?;
    let (document, session) = Document::load(&manifest)?;
    let ctx = egui::Context::default();
    let mut app = EditorApp::new(
        &ctx,
        Some(benchmark_render_state()?),
        document,
        session,
        root,
        super::recents::RecentProjects::load(None),
    );
    app.activate_panel(Panel::Assets)?;
    let mut run = runner(&ctx);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.editor.assets.is_busy() {
        run(&mut app, vec![]);
        ensure!(Instant::now() < deadline, "Assets index did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    run(&mut app, vec![]);
    let output = run(&mut app, vec![]);
    let row = dock_row(&output, "beacon")?;
    let target = viewport_image(&app, &output)?.center() + vec2(22.0, 14.0);
    run(&mut app, vec![Event::PointerMoved(row)]);
    run(
        &mut app,
        vec![
            pointer_button(row, true),
            Event::PointerMoved(target),
            pointer_button(target, false),
        ],
    );
    run(&mut app, vec![]);
    let editor = &mut app.editor;
    let scene = scene_entities(&editor.session, "main").unwrap();
    let [ground, placed] = scene.entities.as_slice() else {
        anyhow::bail!(
            "Expected ground and one placed asset, editor error: {:?}",
            editor.error
        );
    };
    assert_eq!(ground.id, "ground");
    assert_eq!(editor.entities.selected(), Some(placed.id.as_str()));
    assert!(matches!(&placed.visual, Some(EntityVisual::Mesh { asset: id, .. }) if *id == asset));
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(!editor.session.can_undo());
    assert!(!editor.session.is_dirty());
    let scene = scene_entities(&editor.session, "main").unwrap();
    assert_eq!(scene.entities.len(), 1);
    assert_eq!(scene.entities[0].id, "ground");
    Ok(())
}

fn runner(ctx: &egui::Context) -> impl FnMut(&mut EditorApp, Vec<Event>) -> FullOutput + '_ {
    let mut frame = eframe::Frame::_new_kittest();
    move |app, events| {
        ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))),
                events,
                ..Default::default()
            },
            |ui| {
                app.logic(ui.ctx(), &mut frame);
                app.ui(ui, &mut frame);
            },
        )
    }
}

fn dock_row(output: &FullOutput, name: &str) -> Result<Pos2> {
    output
        .shapes
        .iter()
        .find_map(|entry| match &entry.shape {
            Shape::Text(text) if text.galley.text() == name => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        })
        .with_context(|| format!("Dock row {name:?}"))
}

fn viewport_image(app: &EditorApp, output: &FullOutput) -> Result<Rect> {
    let texture = app
        .editor
        .preview
        .as_ref()
        .context("Native viewport preview")?
        .texture_id();
    output
        .shapes
        .iter()
        .find_map(|entry| match &entry.shape {
            Shape::Rect(shape)
                if shape
                    .brush
                    .as_ref()
                    .is_some_and(|brush| brush.fill_texture_id == texture) =>
            {
                Some(shape.rect)
            }
            _ => None,
        })
        .context("Painted viewport image")
}

fn pointer_button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn placement_guide_rect(output: &FullOutput, image: Rect) -> Option<Rect> {
    output.shapes.iter().find_map(|entry| match &entry.shape {
        Shape::Text(text)
            if text.galley.text() == PREFAB
                && image.contains(text.visual_bounding_rect().center()) =>
        {
            Some(entry.clip_rect)
        }
        _ => None,
    })
}
