use super::*;

fn title() -> Result<Document> {
    Document::from_json(include_bytes!(
        "../../../../../projects/showcase/assets/ui/title-screen.json"
    ))
}

#[test]
fn reference_resolution_uses_one_scale_for_preview_anchors_and_pointer_input() -> Result<()> {
    let mut document = title()?;
    document.reference_resolution = Some([1920, 1080]);
    let mut menu = Menu::new(document)?;
    menu.set_pixel_scale(2.0);
    let panel_and_button = |menu: &Menu| {
        let rect = |id| {
            menu.ui()
                .items()
                .iter()
                .find(|item| item.id == id)
                .unwrap()
                .rect
        };
        (rect(1), rect(4))
    };
    let insets = [16.0, 12.0, 20.0, 8.0];
    menu.set_preview(Some((Layer::Pause, insets)));
    menu.layout([1920.0, 1080.0], [0.0; 4])?;
    assert_eq!(menu.ui().scale(), 1.0);
    let (_, reference_button) = panel_and_button(&menu);

    menu.layout([3840.0, 2160.0], [0.0; 4])?;
    assert_eq!(menu.ui().scale(), 2.0);
    let (panel, button) = panel_and_button(&menu);
    assert_eq!(
        button.size(),
        reference_button.size().map(|dimension| dimension * 2.0)
    );
    assert_eq!(panel.min, [16.0, 12.0]);
    assert_eq!(panel.max, [3820.0, 2152.0]);

    menu.set_preview(None);
    for (extent, expected) in [([3440.0, 1440.0], 4.0 / 3.0), ([640.0, 960.0], 1.0 / 3.0)] {
        menu.layout(extent, insets)?;
        assert_eq!(menu.ui().scale(), expected);
        let (panel, button) = panel_and_button(&menu);
        assert_eq!(panel.max, [extent[0] - 20.0, extent[1] - 8.0]);
        assert_eq!(menu.ui().hit_test(button.center()), Some(4));
    }

    menu.use_replay_settings(Settings {
        ui_scale: 1.5,
        ..Settings::default()
    })?;
    menu.layout([3840.0, 2160.0], insets)?;
    assert_eq!(menu.ui().scale(), 3.0);
    let (_, button) = panel_and_button(&menu);
    assert_eq!(menu.ui().hit_test(button.center()), Some(4));
    Ok(())
}

#[test]
fn reference_resolution_is_optional_and_rejects_invalid_dimensions() -> Result<()> {
    let mut document = title()?;
    assert_eq!(document.reference_resolution, None);
    let mut legacy = Menu::new(document.clone())?;
    legacy.set_pixel_scale(2.0);
    legacy.layout([1920.0, 1080.0], [0.0; 4])?;
    assert_eq!(legacy.ui().scale(), 2.0);

    document.reference_resolution = Some([1920, 1080]);
    let bytes = serde_json::to_vec(&document)?;
    assert_eq!(
        Document::from_json(&bytes)?.reference_resolution,
        Some([1920, 1080])
    );
    for resolution in [[0, 1080], [1920, Document::MAX_REFERENCE_DIMENSION + 1]] {
        document.reference_resolution = Some(resolution);
        assert!(document.validate().is_err());
    }
    Ok(())
}
