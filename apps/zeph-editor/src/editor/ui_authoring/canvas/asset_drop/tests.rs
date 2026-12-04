use std::{
    path::Path,
    time::{Duration, Instant},
};

use zeph_asset::AssetId;
use zeph_render::editing::{EditCommand, EditSession};
use zeph_ui::Layer;

use super::*;
use crate::editor::{
    assets::{BrowserKind, IntakeDisposition, PlacementIntake},
    document::Document,
    ui_authoring::PreviewSettings,
};

#[test]
fn image_placement_maps_the_widget_to_safe_area_layout_units() {
    let safe = Rect {
        min: [28.0, 16.0],
        max: [492.0, 284.0],
    };
    let (layout, bounds) = image_placement([245.0, 152.0], safe, 2.0).unwrap();
    assert_eq!(layout.size, Some([128.0, 96.0]));
    assert_eq!(layout.offset, [44.5, 20.0]);
    assert_eq!(bounds.min, [117.0, 56.0]);
    assert_eq!(bounds.max, [373.0, 248.0]);

    let (_, bounds) = image_placement([485.0, 21.0], safe, 2.0).unwrap();
    assert_eq!(bounds.min, [236.0, 16.0]);
    assert_eq!(bounds.max, [492.0, 208.0]);
    assert!(image_placement([20.0, 12.0], safe, 2.0).is_none());
    let (layout, bounds) = image_placement(
        [60.0, 70.0],
        Rect {
            min: [40.0, 40.0],
            max: [120.0, 100.0],
        },
        2.0,
    )
    .unwrap();
    assert_eq!(layout.size, Some([40.0, 30.0]));
    assert_eq!(layout.offset, [0.0, 0.0]);
    assert_eq!(bounds.max, [120.0, 100.0]);
}

#[test]
fn imported_image_placement_requires_the_captured_page() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let (document, session) = Document::load(&root)?;
    let manifest = document.path().to_owned();
    let texture = DraggedAsset {
        id: AssetId::parse("texture/checker")?,
        kind: BrowserKind::Texture,
        project_root: document.root().to_owned(),
    };
    let intake = PlacementIntake {
        asset: texture.clone(),
        disposition: IntakeDisposition::Imported,
    };
    let context = egui::Context::default();
    let mut editor = Editor::new(&context, None, document, session, &root);
    editor.select("runtime-ui".into());
    let (_, id, authored) = attached_document(&editor.session, &editor.selected).unwrap();
    let original = authored.nodes.len();
    let id = id.clone();
    let revision = editor.session.revision();
    let layer = Layer::Settings;
    let layout = Layout {
        offset: [53.0, 80.0],
        size: Some([128.0, 96.0]),
        ..Layout::default()
    };
    let target = || ImportPlacement {
        document: manifest.clone(),
        scene: "runtime-ui".into(),
        revision,
        wayland_generation: None,
        destination: ImportDestination::UiImage {
            document: id.clone(),
            layer,
            layout,
        },
    };
    editor.set_ui_preview(Some(PreviewSettings {
        layer: Layer::Hud,
        ..PreviewSettings::default()
    }))?;
    assert!(editor.finish_imported_drop(target(), &intake).is_err());
    assert!(!editor.session.can_undo());
    editor.set_ui_preview(Some(PreviewSettings {
        layer,
        ..PreviewSettings::default()
    }))?;
    assert!(editor.finish_imported_drop(target(), &intake)?);
    let (_, _, authored) = attached_document(&editor.session, &editor.selected).unwrap();
    assert_eq!(authored.nodes.len(), original + 1);
    let node = authored
        .nodes
        .iter()
        .find(|node| node.id == editor.selected_ui_widget().unwrap().widget)
        .unwrap();
    assert_eq!(node.layout, layout);
    assert_eq!(node.layer, Some(layer));
    assert_eq!(node.image.as_ref().unwrap().texture, texture.id);
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(!editor.session.can_undo());
    assert!(
        texture
            .project_root
            .join("assets")
            .join(texture.id.relative_path())
            .is_file()
    );
    Ok(())
}

#[test]
fn canvas_texture_drop_creates_one_selected_image_on_the_active_page() -> Result<()> {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut editor = Editor::from_session(EditSession::load(&project)?, &project, None);
    editor.select("runtime-ui".into());
    editor.set_ui_preview(Some(PreviewSettings {
        width: 960,
        height: 600,
        insets: [36.0, 18.0, 24.0, 12.0],
        layer: Layer::Settings,
    }))?;
    let texture = AssetId::parse("texture/checker")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    while editor.assets.is_busy() {
        assert!(Instant::now() < deadline, "asset catalog scan timed out");
        editor.assets.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(editor.assets.textures().contains(&texture));
    let context = egui::Context::default();
    let canvas = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(480.0, 300.0));
    let workspace = canvas.expand(30.0);
    let frame = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                focused: true,
                screen_rect: Some(workspace.expand(30.0)),
                events,
                ..egui::RawInput::default()
            },
            |ui| {
                let response = ui.interact(
                    workspace,
                    egui::Id::new("test design canvas drop"),
                    egui::Sense::click_and_drag(),
                );
                editor.interact_ui_canvas(ui, &response, canvas).unwrap();
            },
        )
    };
    let revision = editor.session.revision();
    let (scene, _, document) = attached_document(&editor.session, &editor.selected).unwrap();
    let original_count = document.nodes.len();
    let original_startup = scene_startup_page(scene, document);
    let start = egui::pos2(58.0, 144.0);
    let inside = egui::pos2(275.0, 185.0);
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: BUTTON,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let _ = frame(&mut editor, vec![]);
    for (point, kind, root, accepted) in [
        (
            inside,
            BrowserKind::Texture,
            project.join("another-project"),
            false,
        ),
        (inside, BrowserKind::Mesh, project.clone(), false),
        (
            egui::pos2(90.0, 180.0),
            BrowserKind::Texture,
            project.clone(),
            false,
        ),
        (
            egui::pos2(112.0, 148.0),
            BrowserKind::Texture,
            project.clone(),
            false,
        ),
        (inside, BrowserKind::Texture, project, true),
    ] {
        let _ = frame(
            &mut editor,
            vec![egui::Event::PointerMoved(start), press(start, true)],
        );
        egui::DragAndDrop::set_payload(
            &context,
            DraggedAsset {
                id: texture.clone(),
                kind,
                project_root: root,
            },
        );
        let _ = frame(&mut editor, vec![egui::Event::PointerMoved(point)]);
        assert_eq!(editor.session.revision(), revision);
        let _ = frame(&mut editor, vec![press(point, false)]);
        assert_eq!(editor.session.revision(), revision + u64::from(accepted));
    }
    assert_eq!(editor.session.revision(), revision + 1);
    let selection = editor.selected_ui_widget().unwrap();
    let widget_id = selection.widget;
    let (_, id, document) = attached_document(&editor.session, &editor.selected).unwrap();
    assert_eq!(&selection.document, id);
    assert_eq!(document.nodes.len(), original_count + 1);
    let node = document
        .nodes
        .iter()
        .find(|node| node.id == widget_id)
        .unwrap();
    assert_eq!(node.layer, Some(Layer::Settings));
    assert_eq!(node.kind, Widget::Image);
    assert!(node.parent.is_none());
    let image = node.image.as_ref().unwrap();
    assert_eq!(image.texture, texture);
    assert_eq!(image.fit, ImageFit::Contain);
    let preview = editor
        .ui_authoring
        .preview(id, document, original_startup)?;
    let item = preview
        .items
        .iter()
        .find(|item| item.id == widget_id)
        .unwrap();
    let bounds = canvas_rect(canvas, preview.settings.dimensions(), item.bounds);
    assert!(bounds.center().distance(inside) < 0.1, "{bounds:?}");

    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.session.revision(), revision);
    assert!(!editor.session.can_undo());
    editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(editor.session.revision(), revision + 1);
    let (_, _, document) = attached_document(&editor.session, &editor.selected).unwrap();
    assert_eq!(document.nodes.len(), original_count + 1);
    assert!(document.nodes.iter().any(|node| node.id == widget_id));
    Ok(())
}
