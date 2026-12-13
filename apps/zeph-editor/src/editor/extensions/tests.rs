use super::*;
use crate::editor::{layout::Panel, workspace::EditorApp};
use eframe::egui;
use zeph_render::editing::EditSession;

#[test]
fn asset_review_action_rescans_without_editing_and_respects_package_activation() -> Result<()> {
    let root = tempfile::tempdir()?;
    let package = root.path().join("asset-review.zephextension.json");
    std::fs::write(
        &package,
        include_bytes!("../../../../../projects/showcase/source/asset-review.zephextension.json"),
    )?;
    let session = EditSession::read_manifest(
        &br#"{
            "version":1,"title":"Asset review","default_scene":"room",
            "scenes":[{"id":"room","title":"Room","background":[0,0,0],
            "geometry":{"type":"entities","entities":[]}}]
        }"#[..],
    )?;
    let mut editor = Editor::from_session(session, root.path(), None);
    let original = editor.session.manifest_json()?;
    let command = "asset-review/scan-sources";
    let panel = PanelId::new("asset-review/sources").unwrap();
    editor.install_extension_package(&package)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while editor.assets.is_busy() {
        editor.assets.poll();
        ensure!(
            std::time::Instant::now() < deadline,
            "Asset index scan timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    editor.invoke_action(command, None)?;
    assert!(editor.assets.is_busy());
    assert_eq!(
        editor.extensions.take_panel_focus(),
        Some(Panel::Plugin(panel))
    );
    assert!(editor.invoke_action(command, None).is_err());
    assert_eq!(editor.session.manifest_json()?, original);
    assert!(!editor.session.can_undo());
    assert!(!root.path().join("assets/plugin").exists());

    editor.extensions.panel_focus = Some((panel, Panel::Assets));
    editor.set_extension_enabled("asset-review", false)?;
    assert_eq!(editor.extensions.take_panel_focus(), None);
    assert!(editor.invoke_action(command, None).is_err());
    assert!(editor.extensions.packages.dock(panel).is_none());
    editor.set_extension_enabled("asset-review", true)?;
    assert!(editor.extensions.packages.dock(panel).is_some());
    assert_eq!(editor.session.manifest_json()?, original);
    Ok(())
}

#[test]
fn plugin_named_tab_and_shared_tools_open_and_disable_independently_of_builtins() -> Result<()> {
    let root = tempfile::tempdir()?;
    let session = EditSession::read_manifest(
        &br#"{
            "version":1,"title":"Plugin test","default_scene":"main",
            "scenes":[{"id":"main","title":"Main","background":[0,0,0],
            "geometry":{"type":"entities","entities":[]}}]
        }"#[..],
    )?;
    let editor = Editor::from_session(session, root.path(), None);
    let mut app = EditorApp::from_editor(editor, root.path(), Some(root.path().into()));
    let id = PanelId::new("showcase-tools/scene-summary").unwrap();
    let panel = Panel::Plugin(id);
    assert_eq!(
        app.editor.extensions.dock_panel(id).unwrap().label,
        "Scene Summary"
    );
    assert!(!app.layout.panel_visible(panel));
    app.activate_panel(panel)?;
    assert!(app.layout.panel_active(panel));
    assert!(!app.layout.panel_visible(Panel::ExtensionTools));
    app.activate_panel(Panel::ExtensionTools)?;
    assert!(app.layout.panel_visible(panel));
    let layout = app.layout.snapshot()?;
    app.editor.set_extension_enabled("showcase-tools", false)?;
    app.sync_extension_panels();
    assert!(!app.layout.panel_visible(Panel::ExtensionTools));
    assert!(!app.layout.panel_visible(panel));
    assert!(app.layout.panel_visible(Panel::Hierarchy));
    assert!(app.activate_panel(panel).is_err());
    app.layout.apply_snapshot(layout.clone())?;
    app.sync_extension_panels();
    assert!(!app.layout.panel_visible(panel));
    app.editor.set_extension_enabled("showcase-tools", true)?;
    app.layout.apply_snapshot(layout)?;
    app.sync_extension_panels();
    assert!(app.layout.panel_visible(panel));
    assert!(app.layout.panel_visible(Panel::ExtensionTools));
    Ok(())
}

#[test]
fn plugin_panel_uses_registered_actions_and_undo() -> Result<()> {
    let root = tempfile::tempdir()?;
    let session = EditSession::read_manifest(
        &br#"{
            "version":1,"title":"Plugin test","default_scene":"main",
            "scenes":[{"id":"main","title":"Main","background":[0,0,0],
            "geometry":{"type":"entities","entities":[]}}]
        }"#[..],
    )?;
    let mut editor = Editor::from_session(session, root.path(), None);
    let original = editor.session.manifest_json()?;
    let tool = editor.extensions.find("showcase-tools/marker-tools")?;
    assert!(
        editor
            .panel_action(tool, "showcase-tools/import-glb")
            .is_none()
    );
    assert!(editor.panel_action(tool, "undo").is_none());
    assert!(editor.panel_action(tool, "other/insert-marker").is_none());

    let context = egui::Context::default();
    let draw = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320.0, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.extension_panels(ui),
        )
    };
    fn find_label(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(entry) if entry.galley.text() == text => {
                Some(entry.visual_bounding_rect().center())
            }
            egui::Shape::Vec(children) => children.iter().find_map(|child| find_label(child, text)),
            _ => None,
        }
    }
    let view = draw(&mut editor, vec![]);
    let position = view
        .shapes
        .iter()
        .find_map(|shape| find_label(&shape.shape, "Insert marker"))
        .context("missing contributed tool")?;
    let button = |pressed| egui::Event::PointerButton {
        pos: position,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    };
    draw(
        &mut editor,
        vec![
            egui::Event::PointerMoved(position),
            button(true),
            button(false),
        ],
    );
    assert_eq!(
        scene_entities(&editor.session, "main").unwrap().entities[0].id,
        "showcase-marker-1"
    );
    editor.invoke_action("undo", None)?;
    assert_eq!(editor.session.manifest_json()?, original);

    editor.set_extension_enabled("showcase-tools", false)?;
    assert!(!editor.extensions.has_shared_panels());
    let view = draw(&mut editor, vec![]);
    assert!(
        view.shapes
            .iter()
            .all(|shape| find_label(&shape.shape, "Insert marker").is_none())
    );
    Ok(())
}

#[test]
fn registered_offset_widget_applies_atomic_edits_and_disappears_on_disable() -> Result<()> {
    let manifest = br#"{
        "version":1,"title":"Widget test","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"a","name":"A","components":[{"type":"zeph/visual-offset","version":1,"fields":{"x":1}}]},
                {"id":"b","name":"B","components":[{"type":"zeph/visual-offset","version":1,"fields":{"enabled":false,"y":2,"z":3}}]}
            ]}}]
    }"#;
    let root = tempfile::tempdir()?;
    let session = EditSession::read_manifest(&manifest[..])?;
    let mut editor = Editor::from_session(session, root.path(), None);
    let scene = scene_entities(&editor.session, "workshop").expect("fixture scene");
    assert!(
        editor
            .entities
            .select_entity("workshop", scene, Some("a"), false)
    );
    assert!(
        editor
            .entities
            .select_entity("workshop", scene, Some("b"), true)
    );
    let initial = editor.session.manifest_json()?;

    let context = egui::Context::default();
    let draw = |editor: &mut Editor, events| {
        context
            .run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(440.0, 1000.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| editor.inspector(ui),
            )
            .shapes
    };
    fn label(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(entry) if entry.galley.text() == text => {
                Some(entry.visual_bounding_rect().center())
            }
            egui::Shape::Vec(children) => children.iter().find_map(|child| label(child, text)),
            _ => None,
        }
    }
    let position = |shapes: &[egui::epaint::ClippedShape], text| {
        shapes.iter().find_map(|shape| label(&shape.shape, text))
    };
    let click = |pos| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
    };

    let match_xyz = position(&draw(&mut editor, Vec::new()), "Match active XYZ")
        .expect("registered match tool");
    editor.session.begin_transaction()?;
    draw(&mut editor, click(match_xyz));
    editor.session.cancel_transaction()?;
    assert_eq!(editor.session.manifest_json()?, initial);
    assert!(!editor.session.can_undo());

    let match_xyz = position(&draw(&mut editor, Vec::new()), "Match active XYZ").unwrap();
    draw(&mut editor, click(match_xyz));
    let matched = editor.session.manifest_json()?;
    let scene = scene_entities(&editor.session, "workshop").unwrap();
    assert_eq!(
        scene.entities[0].components.visual_offset(),
        [0.0, 2.0, 3.0]
    );
    assert_eq!(scene.entities[1].components.visual_offset(), [0.0; 3]);
    assert_eq!(
        scene.entities[1]
            .components
            .get("zeph/visual-offset")
            .unwrap()
            .fields()["enabled"],
        false
    );

    let reset_xyz = position(&draw(&mut editor, Vec::new()), "Reset XYZ").unwrap();
    draw(&mut editor, click(reset_xyz));
    let scene = scene_entities(&editor.session, "workshop").unwrap();
    assert!(
        scene.entities[0]
            .components
            .get("zeph/visual-offset")
            .unwrap()
            .fields()
            .is_empty()
    );
    assert_eq!(
        scene.entities[1]
            .components
            .get("zeph/visual-offset")
            .unwrap()
            .fields()
            .len(),
        1
    );
    editor.invoke_action("undo", None)?;
    assert_eq!(editor.session.manifest_json()?, matched);
    editor.invoke_action("undo", None)?;
    assert_eq!(editor.session.manifest_json()?, initial);
    assert!(!editor.session.can_undo());

    editor.set_extension_enabled("showcase-tools", false)?;
    let shapes = draw(&mut editor, Vec::new());
    assert!(position(&shapes, "Reset XYZ").is_none());
    assert!(position(&shapes, "Match active XYZ").is_none());
    assert!(position(&shapes, "Visual Offset").is_some());
    assert_eq!(editor.session.manifest_json()?, initial);
    Ok(())
}

#[test]
fn marker_size_renders_in_the_inspector_only_while_registered() -> Result<()> {
    use egui::accesskit::{Action, ActionData, ActionRequest, TreeId};

    let manifest = br#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[]}}]
    }"#;
    let root = tempfile::tempdir()?;
    let session = EditSession::read_manifest(&manifest[..])?;
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.invoke_action("showcase-tools/insert-marker", None)?;

    fn painted_text(shape: &egui::Shape, expected: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.text() == expected,
            egui::Shape::Vec(children) => {
                children.iter().any(|child| painted_text(child, expected))
            }
            _ => false,
        }
    }

    let context = egui::Context::default();
    context.enable_accesskit();
    let draw_events = |editor: &mut Editor, events| {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(205.0, 1300.0),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.inspector(ui),
        )
    };
    let draw = |editor: &mut Editor, key: Option<egui::Key>| {
        draw_events(
            editor,
            key.into_iter()
                .flat_map(|key| {
                    [true, false].map(|pressed| egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                        repeat: false,
                    })
                })
                .collect(),
        )
    };
    let focus = |editor: &mut Editor, target: egui::accesskit::NodeId| {
        for _ in 0..50 {
            if context.memory(|memory| memory.focused().map(|id| id.accesskit_id())) == Some(target)
            {
                return;
            }
            draw(editor, Some(egui::Key::Tab));
        }
        panic!("Marker size control was not reached by Tab");
    };
    let output = draw(&mut editor, None);
    assert!(
        output
            .shapes
            .iter()
            .any(|entry| painted_text(&entry.shape, MarkerSize::LABEL))
    );
    let tree = output.platform_output.accesskit_update.unwrap();
    let (field, _) = tree
        .nodes
        .iter()
        .find(|(_, node)| {
            node.label() == Some(MarkerSize::LABEL)
                && node.description() == Some(MarkerSize::HELP)
                && !node.labelled_by().is_empty()
        })
        .expect("labelled Marker size control");
    let (apply, node) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Apply Marker size"))
        .expect("named Apply action");
    assert!(node.is_disabled());
    assert_eq!(node.description(), Some("Change the size to enable Apply."));

    let revision = editor.session.revision();
    let history = editor.session.undo_history().len();
    let original = editor.session.manifest_json()?;
    let send = |editor: &mut Editor, action, target_node, data| {
        draw_events(
            editor,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node,
                data,
            })],
        );
    };
    let set = |editor: &mut Editor, value| {
        send(
            editor,
            Action::SetValue,
            *field,
            Some(ActionData::NumericValue(value)),
        );
    };
    set(&mut editor, 0.0);
    let output = draw(&mut editor, None);
    let invalid = "Enter a finite, nonzero scale multiplier.";
    let tree = output.platform_output.accesskit_update.unwrap();
    assert!(
        tree.nodes
            .iter()
            .any(|(id, node)| id == field && node.description() == Some(invalid))
    );
    assert!(tree.nodes.iter().any(|(id, node)| id == apply
        && node.is_disabled()
        && node.description() == Some(invalid)));
    assert!(
        output
            .shapes
            .iter()
            .any(|entry| painted_text(&entry.shape, invalid))
    );
    send(&mut editor, Action::Click, *apply, None);

    set(&mut editor, 10_000_000.0);
    draw(&mut editor, None);
    send(&mut editor, Action::Click, *apply, None);
    let tree = draw(&mut editor, None)
        .platform_output
        .accesskit_update
        .unwrap();
    assert!(tree.nodes.iter().any(|(id, node)| {
        id == apply
            && node.is_disabled()
            && node
                .description()
                .is_some_and(|text| text.contains("out-of-range or singular world transform"))
    }));
    assert!(editor.error.is_none());
    assert_eq!(editor.session.revision(), revision);
    assert_eq!(editor.session.undo_history().len(), history);
    assert_eq!(editor.session.manifest_json()?, original);

    let saved_size = scene_entities(&editor.session, "workshop")
        .unwrap()
        .entities[0]
        .transform
        .scale[0];
    set(&mut editor, f64::from(saved_size));
    focus(&mut editor, *field);
    draw(&mut editor, Some(egui::Key::ArrowUp));
    assert_eq!(editor.session.revision(), revision);
    assert_eq!(editor.session.manifest_json()?, original);

    editor.session.begin_transaction()?;
    let output = draw(&mut editor, None);
    let tree = output.platform_output.accesskit_update.unwrap();
    assert!(tree.nodes.iter().any(|(id, node)| {
        id == apply
            && node.is_disabled()
            && node.description()
                == Some("Finish or cancel the current edit before changing Marker size.")
    }));
    editor.session.cancel_transaction()?;

    focus(&mut editor, *apply);
    draw(&mut editor, Some(egui::Key::Enter));
    assert_eq!(editor.session.revision(), revision + 1);
    let scale = scene_entities(&editor.session, "workshop")
        .unwrap()
        .entities[0]
        .transform
        .scale;
    assert!((scale[0] - 0.25).abs() < 1e-6);
    assert_eq!(scale, [scale[0]; 3]);
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.session.manifest_json()?, original);

    let output = context.run_ui(egui::RawInput::default(), |ui| {
        editor.hierarchy(ui);
    });
    assert!(
        !output
            .shapes
            .iter()
            .any(|entry| painted_text(&entry.shape, MarkerSize::LABEL))
    );

    editor.set_extension_enabled("showcase-tools", false)?;
    assert!(editor.set_extension_property(MarkerSize::ID, 0.5).is_err());
    let output = draw(&mut editor, None);
    assert!(
        !output
            .shapes
            .iter()
            .any(|entry| painted_text(&entry.shape, MarkerSize::LABEL))
    );
    assert_eq!(editor.entities.selected(), Some("showcase-marker-1"));
    Ok(())
}
