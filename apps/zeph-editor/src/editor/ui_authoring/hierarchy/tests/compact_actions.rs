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
    assert!(text_position(&lost, show_document).is_none());

    draw(
        true,
        vec![egui::Event::WindowFocused(true), invoke(actions)],
    );
    assert!(text_position(&draw(true, Vec::new()), show_document).is_some());
    let escaped = draw(
        true,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(text_position(&escaped, show_document).is_none());

    draw(false, vec![egui::Event::WindowFocused(false)]);
    draw(false, vec![invoke(actions)]);
    let item = button_id(&draw(false, Vec::new()), show_document);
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
