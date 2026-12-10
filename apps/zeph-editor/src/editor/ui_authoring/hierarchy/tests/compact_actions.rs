use anyhow::Result;
use eframe::egui::{
    self,
    accesskit::{Action, ActionRequest, NodeId, Role, TreeId},
};

use super::{shared_ui_editor, text_position};

#[test]
fn compact_hierarchy_accessibility_can_reveal_ui_document_without_window_focus() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut editor = shared_ui_editor(root.path(), "Signal Garden", "Lantern Courtyard")?;
    let revision = editor.session.revision();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut draw = |focused, events| {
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
                    let pane = egui::Rect::from_min_size(
                        ui.available_rect_before_wrap().min,
                        egui::vec2(90.0, 61.0),
                    );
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

fn button_id(output: &egui::FullOutput, caption: &str) -> NodeId {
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
        .unwrap_or_else(|| panic!("Cannot locate accessible button {caption}"))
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
