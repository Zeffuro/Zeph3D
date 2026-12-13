use anyhow::Result;
use eframe::egui::{
    self,
    accesskit::{Action, ActionRequest, NodeId, Role, Toggled, TreeId},
};
use zeph_render::{RuntimeUiMode, editing::EditCommand};
use zeph_ui::Layer;

use super::{
    DocumentSection, Editor, HierarchyReveal, shared_ui_editor, text_center, text_position,
};

#[test]
fn compact_hierarchy_heading_opens_attached_ui_document_without_menu() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Garden", "Lantern Courtyard")?;
    let revision = editor.session.revision();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let narrow = egui::vec2(90.0, 61.0);
    let initial = draw_hierarchy(&ctx, &mut editor, narrow, false, Vec::new());
    let action_name = "Show attached UI document";
    let action = button_id(&initial, action_name);
    button_id(&initial, "Hierarchy actions");
    let title = text_center(&initial, "Garden");
    let heading_action = text_center(&initial, "UI");
    let filter = text_center(&initial, "Filter");
    assert!(title.x < heading_action.x && (title.y - heading_action.y).abs() < 5.0);
    assert!(heading_action.y < filter.y);
    assert!(text_position(&initial, "Show UI Document").is_none());
    assert!(editor.runtime_ui_preview().is_none());

    draw_hierarchy(&ctx, &mut editor, narrow, false, vec![invoke(action)]);

    assert_eq!(editor.runtime_ui_preview().unwrap().layer, Layer::Hud);
    let focus = editor.ui_authoring.document_focus.as_ref().unwrap();
    assert_eq!(focus.scene, "garden");
    assert_eq!(focus.document.as_str(), "ui/shared");
    assert!(matches!(
        editor.ui_authoring.reveal_document_section,
        Some(DocumentSection::Document)
    ));
    assert!(matches!(
        editor.ui_authoring.reveal_hierarchy_page,
        Some(HierarchyReveal::Unfiltered)
    ));

    let wide = draw_hierarchy(
        &ctx,
        &mut editor,
        egui::vec2(420.0, 300.0),
        false,
        Vec::new(),
    );
    assert!(find_button_id(&wide, action_name).is_none());
    assert!(text_position(&wide, "Show UI Document").is_some());
    assert_eq!(editor.session.revision(), revision);
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn compact_hierarchy_accessibility_can_reveal_ui_document_without_window_focus() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    let revision = editor.session.revision();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut draw = |focused, events| {
        draw_hierarchy(&ctx, &mut editor, egui::vec2(90.0, 61.0), focused, events)
    };
    let actions = button_id(&draw(false, Vec::new()), "Hierarchy actions");
    let show_document = "Show UI Document";
    assert!(text_position(&draw(false, Vec::new()), show_document).is_none());
    draw(false, vec![invoke(actions)]);
    let open = draw(false, Vec::new());
    assert!(text_position(&open, show_document).is_some());

    draw(true, vec![egui::Event::WindowFocused(true)]);
    let lost = draw(false, vec![egui::Event::WindowFocused(false)]);
    assert!(text_position(&lost, show_document).is_some());

    let escaped = draw(
        false,
        vec![egui::Event::WindowFocused(false), press(egui::Key::Escape)],
    );
    assert!(text_position(&escaped, show_document).is_none());
    assert_eq!(
        ctx.memory(|memory| memory.focused().map(|id| id.accesskit_id())),
        Some(actions)
    );

    draw(
        true,
        vec![egui::Event::WindowFocused(true), press(egui::Key::Enter)],
    );
    let keyboard_open = draw(true, Vec::new());
    assert!(text_position(&keyboard_open, show_document).is_some());
    let add_root = button_id(&keyboard_open, "Add root…");
    draw(true, vec![press(egui::Key::Tab)]);
    assert_eq!(
        ctx.memory(|memory| memory.focused().map(|id| id.accesskit_id())),
        Some(add_root),
        "first Tab should move to a menu action"
    );
    let lost = draw(false, vec![egui::Event::WindowFocused(false)]);
    assert!(text_position(&lost, show_document).is_some());

    let outside = egui::pos2(420.0, 320.0);
    draw(
        true,
        vec![
            egui::Event::WindowFocused(true),
            egui::Event::PointerMoved(outside),
            pointer_button(outside, true),
        ],
    );
    draw(true, vec![pointer_button(outside, false)]);
    assert!(text_position(&draw(true, Vec::new()), show_document).is_none());

    draw(false, vec![egui::Event::PointerGone, invoke(actions)]);
    let item = button_id(&draw(false, Vec::new()), show_document);
    draw(true, vec![egui::Event::WindowFocused(true)]);
    let lost = draw(false, vec![egui::Event::WindowFocused(false)]);
    assert_eq!(button_id(&lost, show_document), item);
    draw(false, vec![invoke(item)]);
    assert!(text_position(&draw(false, Vec::new()), show_document).is_none());
    assert!(editor.runtime_ui_preview().is_some());
    assert_eq!(editor.session.revision(), revision);
    assert!(!editor.session.can_undo());
    Ok(())
}

#[test]
fn compact_hierarchy_announces_document_scope_and_opens_its_keyboard_menu() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    let revision = editor.session.revision();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let narrow = egui::vec2(90.0, 185.0);
    let wide = egui::vec2(420.0, 300.0);
    let draw = |editor: &mut Editor, size, events| draw_hierarchy(&ctx, editor, size, true, events);
    let initial = draw(&mut editor, narrow, Vec::new());
    let reveal = button_id(&initial, "Show attached UI document");
    draw(&mut editor, narrow, vec![invoke(reveal)]);
    let compact = draw(&mut editor, narrow, Vec::new());
    let (row, node) = document_node(&compact);
    assert_eq!(node.toggled(), Some(Toggled::True));
    assert_eq!(
        node.description(),
        Some(concat!(
            "Shared UI document. Changes apply to every scene that uses it. ",
            "Edit in context opens this scene's UI settings. Press Shift+F10 for document actions."
        ))
    );
    assert!(find_button_id(&compact, "Document actions").is_none());
    assert!(text_position(&compact, "UI").is_some());

    draw(
        &mut editor,
        narrow,
        vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::Focus,
            target_tree: TreeId::ROOT,
            target_node: row,
            data: None,
        })],
    );
    let popup = draw(
        &mut editor,
        narrow,
        vec![egui::Event::Key {
            key: egui::Key::F10,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        }],
    );
    let shared_action = button_id(&popup, "Open shared document");
    button_id(&popup, "Edit in context");
    assert_eq!(
        ctx.memory(|memory| memory.focused().map(|id| id.accesskit_id())),
        Some(shared_action)
    );
    draw(&mut editor, narrow, vec![press(egui::Key::Escape)]);
    assert_eq!(editor.session.revision(), revision);
    assert!(!editor.session.can_undo());

    let expanded = draw(&mut editor, wide, Vec::new());
    button_id(&expanded, "Document actions");
    assert!(
        document_node(&expanded)
            .1
            .description()
            .unwrap()
            .ends_with("Open Document actions for more options.")
    );

    editor.apply_edit(EditCommand::SetSceneRuntimeUiMode {
        scene: "courtyard".into(),
        mode: RuntimeUiMode::Disabled,
    })?;
    let scene_only = draw(&mut editor, wide, Vec::new());
    assert!(
        document_node(&scene_only)
            .1
            .description()
            .unwrap()
            .starts_with("Scene-specific UI document. Changes apply only to this scene.")
    );
    Ok(())
}

fn document_node(output: &egui::FullOutput) -> (NodeId, &egui::accesskit::Node) {
    let (id, node) = output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("UI Document") && node.toggled().is_some())
        .expect("accessible UI Document row");
    (*id, node)
}

fn draw_hierarchy(
    ctx: &egui::Context,
    editor: &mut Editor,
    size: egui::Vec2,
    focused: bool,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    ctx.run_ui(
        egui::RawInput {
            focused,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(440.0, 340.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let pane = egui::Rect::from_min_size(ui.available_rect_before_wrap().min, size);
                ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                    ui.shrink_clip_rect(egui::Rect::from_min_max(
                        pane.min,
                        pane.max + egui::vec2(0.0, 6.0),
                    ));
                    editor.hierarchy(ui);
                });
            });
        },
    )
}

fn button_id(output: &egui::FullOutput, caption: &str) -> NodeId {
    find_button_id(output, caption)
        .unwrap_or_else(|| panic!("Cannot locate accessible button {caption}"))
}

fn find_button_id(output: &egui::FullOutput, caption: &str) -> Option<NodeId> {
    output
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("compact Hierarchy accessibility tree")
        .nodes
        .iter()
        .find_map(|(id, node)| {
            (node.role() == Role::Button && node.label() == Some(caption)).then_some(*id)
        })
}

fn invoke(id: NodeId) -> egui::Event {
    egui::Event::AccessKitActionRequest(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: id,
        data: None,
    })
}

fn press(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}
