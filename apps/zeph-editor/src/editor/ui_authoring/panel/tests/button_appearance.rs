use super::*;

#[test]
fn button_appearance_inspector_shares_edits_between_pages_through_history() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    panel
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    panel.click("Create appearance…");
    panel.click("e.g. main-menu");
    panel.replace_text("Relay-Menu");
    panel.click("Create and link");
    assert_eq!(
        panel.saved().button_appearance.as_deref(),
        Some("relay-menu")
    );

    let (document, _) = document_for_scene(&panel.editor.session, &panel.editor.selected).unwrap();
    let document = document.clone();
    panel.editor.select_ui_widget(Some(WidgetSelection {
        document: document.clone(),
        widget: 11,
    }))?;
    panel.widget = 11;
    panel.click("Default button");
    panel.click("relay-menu");
    assert_eq!(
        panel.saved().button_appearance.as_deref(),
        Some("relay-menu")
    );
    let fill = fill_swatch(
        &mut panel,
        "Pressed fill",
        zeph_ui::ButtonFills::default().pressed,
    );
    let width_label = panel.position("Frame width");
    panel.click_at(egui::pos2(fill.x, width_label.y));
    panel.replace_text("3");
    panel.press(egui::Key::Enter);
    panel.draw(Vec::new());

    let read = |session: &EditSession| session.project().runtime_ui(&document).unwrap().clone();
    let authored = read(&panel.editor.session);
    for node in authored
        .nodes
        .iter()
        .filter(|node| [5, 11].contains(&node.id))
    {
        assert_eq!(authored.button_fills(node).unwrap().frame.width, 3.0);
    }
    panel.undo()?;
    let reverted = read(&panel.editor.session);
    assert_eq!(
        reverted.button_appearances["relay-menu"].fills.frame.width,
        0.0
    );
    assert_eq!(
        panel.saved().button_appearance.as_deref(),
        Some("relay-menu")
    );
    panel.editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(read(&panel.editor.session), authored);
    let saved = panel.editor.session.manifest_json()?;
    assert_eq!(
        read(&EditSession::read_manifest(saved.as_slice())?),
        authored
    );

    panel.click("relay-menu");
    panel.click("Make fills local");
    assert!(panel.saved().button_appearance.is_none());
    assert_eq!(
        panel.saved().button_fills.as_ref().unwrap().frame.width,
        3.0
    );
    Ok(())
}

#[test]
fn button_appearance_inspector_commits_one_color_change_when_the_picker_closes() -> Result<()> {
    let mut panel = WidgetPanel::new(5)?;
    panel.context.all_styles_mut(|style| {
        style.animation_time = 0.0;
        style.visuals.numeric_color_space = egui::style::NumericColorSpace::GammaByte;
    });
    panel.click("Create appearance…");
    panel.click("e.g. main-menu");
    panel.replace_text("relay-menu");
    panel.click("Create and link");
    let read = |panel: &WidgetPanel| {
        let (_, document) =
            document_for_scene(&panel.editor.session, &panel.editor.selected).unwrap();
        document.button_appearances["relay-menu"].fills.pressed
    };
    let original = read(&panel);
    let point = fill_swatch(&mut panel, "Pressed fill", original);
    panel.click_at(point);
    let red = egui::ecolor::Hsva::from_rgb(original).to_srgba_unmultiplied()[0];
    panel.click(&red.to_string());
    panel.replace_text("223");
    panel.press(egui::Key::Enter);
    assert_eq!(read(&panel), original);
    panel.click_at(egui::pos2(630.0, 20.0));
    let change = egui::ecolor::Hsva::from_rgb(read(&panel)).to_srgba_unmultiplied();
    assert_eq!(change[0], 223);
    panel.undo()?;
    assert_eq!(read(&panel), original);
    panel.undo()?;
    assert!(panel.saved().button_appearance.is_none());
    Ok(())
}

fn fill_swatch(panel: &mut WidgetPanel, label: &str, rgb: [f32; 3]) -> egui::Pos2 {
    let swatch = egui::ecolor::Hsva::from_rgb(rgb).to_srgba_unmultiplied();
    let label = panel.position(label);
    panel
        .draw(Vec::new())
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect)
                if rect.fill.to_array() == swatch
                    && rect.rect.center().x > label.x
                    && (rect.rect.center().y - label.y).abs() < 5.0 =>
            {
                Some(rect.rect.center())
            }
            _ => None,
        })
        .expect("Button fill swatch")
}
