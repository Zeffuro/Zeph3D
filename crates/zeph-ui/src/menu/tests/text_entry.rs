use super::*;

const NAME: WidgetId = 23;

fn profile() -> Result<Menu> {
    let bytes = include_bytes!("../../../../../projects/showcase/assets/ui/text-entry.json");
    let mut menu = Menu::new(Document::from_json(bytes)?)?;
    menu.layout([960.0, 600.0], [0.0; 4])?;
    Ok(menu)
}

fn edit(menu: &mut Menu, edit: TextEdit) -> Result<bool> {
    menu.command(Command::Text { edit })
}

fn type_name(menu: &mut Menu, text: &str) -> Result<bool> {
    edit(menu, TextEdit::Insert { text: text.into() })
}

#[test]
fn paste_preserves_graphemes_and_rejects_multiline_or_unsupported_text() -> Result<()> {
    let mut menu = profile()?;
    menu.enable_unicode_entry();
    open_settings(&mut menu)?;
    menu.command(Command::Activate)?;
    assert!(menu.ui().selected_entry_text().is_none());
    let prefix = "x".repeat(crate::MAX_ENTRY_BYTES - 2);
    let payload = format!("{prefix}e\u{301}🐱");
    edit(
        &mut menu,
        TextEdit::from_text_input(&payload, true).expect("valid Unicode paste"),
    )?;
    assert_eq!(menu.ui().text_view(NAME).unwrap().text, prefix);
    edit(&mut menu, TextEdit::SelectAll)?;
    assert_eq!(menu.ui().selected_entry_text(), Some(prefix.as_str()));
    assert!(TextEdit::from_text_input("multi\r\nline", true).is_none());
    assert!(TextEdit::from_text_input("Café", false).is_none());
    edit(
        &mut menu,
        TextEdit::Preedit {
            text: "Σ".into(),
            cursor: None,
        },
    )?;
    assert!(menu.ui().selected_entry_text().is_none());
    edit(&mut menu, TextEdit::Cancel)?;
    assert_eq!(menu.ui().selected_entry_text(), Some(prefix.as_str()));
    edit(
        &mut menu,
        TextEdit::from_text_input("Café🐱", true).expect("valid Unicode paste"),
    )?;
    assert_eq!(menu.ui().text_view(NAME).unwrap().text, "Café🐱");
    Ok(())
}

#[test]
fn unicode_pointer_graphemes_and_composition_share_the_shaped_cursor() -> Result<()> {
    let mut menu = profile()?;
    menu.enable_unicode_entry();
    open_settings(&mut menu)?;
    menu.command(Command::Activate)?;
    let prefix = "e\u{301}";
    type_name(&mut menu, &format!("{prefix}🐱"))?;
    edit(
        &mut menu,
        TextEdit::Move {
            motion: TextMotion::Left,
            extend: true,
        },
    )?;
    let view = menu.ui.text_view(NAME).unwrap();
    assert_eq!(view.selection, 3..7);
    let point = |edge: usize| {
        [
            view.bounds.min[0] + (view.selection_x[edge] - view.scroll) * view.glyph_size,
            view.bounds.center()[1],
        ]
    };
    let positions = [point(0), point(1)];
    for (phase, position) in [
        (PointerPhase::Down, positions[0]),
        (PointerPhase::Move, positions[1]),
        (PointerPhase::Up, positions[1]),
    ] {
        menu.command(Command::Pointer {
            id: 1,
            phase,
            position,
        })?;
    }
    edit(
        &mut menu,
        TextEdit::Preedit {
            text: "é".into(),
            cursor: Some([0, 2]),
        },
    )?;
    let view = menu.ui.text_view(NAME).unwrap();
    assert_eq!(view.text, format!("{prefix}é"));
    assert_eq!(view.composition, Some(3..5));
    assert!(menu.snapshot().effective.profile_name.is_empty());
    assert!(
        edit(
            &mut menu,
            TextEdit::Preedit {
                text: "é".into(),
                cursor: Some([0, 1])
            }
        )
        .is_err()
    );
    edit(&mut menu, TextEdit::Cancel)?;
    assert_eq!(menu.ui.text_view(NAME).unwrap().selection, 3..7);
    edit(
        &mut menu,
        TextEdit::Preedit {
            text: "Σ".into(),
            cursor: None,
        },
    )?;
    edit(
        &mut menu,
        TextEdit::Preedit {
            text: String::new(),
            cursor: None,
        },
    )?;
    edit(&mut menu, TextEdit::ImeCommit { text: "Σ".into() })?;
    assert_eq!(menu.ui.text_view(NAME).unwrap().text, format!("{prefix}Σ"));
    edit(
        &mut menu,
        TextEdit::Move {
            motion: TextMotion::Left,
            extend: false,
        },
    )?;
    edit(&mut menu, TextEdit::Backspace)?;
    assert_eq!(menu.ui.text_view(NAME).unwrap().text, "Σ");
    edit(&mut menu, TextEdit::Next { backwards: false })?;
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().saved.profile_name, "Σ");
    Ok(())
}

#[test]
fn imported_entry_face_shapes_draft_preedit_selection_and_saved_value() -> Result<()> {
    use zeph_text::{GlyphSource, Typeface};

    let mut document = Document::from_json(include_bytes!(
        "../../../../../projects/showcase/assets/ui/text-entry.json"
    ))?;
    let font = AssetId::parse("font/profile")?;
    let node = document
        .nodes
        .iter_mut()
        .find(|node| node.id == NAME)
        .unwrap();
    node.typeface = Some(font.clone());
    node.font_size = Some(40.0);
    let face = Arc::new(Typeface::from_bytes(
        include_bytes!("../../../../zeph-text/fonts/Ubuntu-Light.ttf").to_vec(),
    )?);
    let mut menu = Menu::new(document)?;
    menu.set_entry_typeface(font, Arc::clone(&face));
    menu.layout([960.0, 600.0], [0.0; 4])?;
    open_settings(&mut menu)?;
    menu.command(Command::Activate)?;
    type_name(&mut menu, "é👋")?;
    let line = zeph_text::edit_line_with_typeface("é👋", Some(&face));
    let view = menu.ui().text_view(NAME).unwrap();
    let glyphs = view.glyphs.unwrap();
    assert_eq!(glyphs[0].source, GlyphSource::Project);
    assert_eq!(glyphs[1].source, GlyphSource::Bundled);
    assert!(view.glyph_size > 20.0 && view.glyph_size < 40.0);
    let before_emoji = line.stops[1].1;
    let point = [
        view.bounds.min[0] + (before_emoji - view.scroll) * view.glyph_size,
        view.bounds.center()[1],
    ];
    assert_eq!(
        menu.ui().text_ime_area().unwrap().1.min[0],
        view.bounds.min[0] + (line.stops[2].1 - view.scroll) * view.glyph_size
    );
    menu.command(Command::Pointer {
        id: 1,
        phase: PointerPhase::Down,
        position: point,
    })?;
    menu.command(Command::Pointer {
        id: 1,
        phase: PointerPhase::Up,
        position: point,
    })?;
    assert_eq!(menu.ui().text_view(NAME).unwrap().caret, Some(2));
    edit(
        &mut menu,
        TextEdit::Preedit {
            text: "g".into(),
            cursor: Some([1, 1]),
        },
    )?;
    let view = menu.ui().text_view(NAME).unwrap();
    assert_eq!(view.composition, Some(2..3));
    let descender = &view.glyphs.unwrap()[1];
    assert_eq!(descender.source, GlyphSource::Project);
    assert!(descender.max[1] > 1.0);
    assert!(view.text_top + descender.max[1] * view.glyph_size <= view.bounds.max[1]);
    edit(&mut menu, TextEdit::ImeCommit { text: "g".into() })?;
    edit(&mut menu, TextEdit::Next { backwards: false })?;
    let view = menu.ui().text_view(NAME).unwrap();
    assert_eq!(view.text, "ég👋");
    assert!(view.caret.is_none());
    assert_eq!(view.glyphs.unwrap()[1].source, GlyphSource::Project);
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().saved.profile_name, "ég👋");
    Ok(())
}

#[test]
fn field_owns_pointer_selection_and_bounded_ascii_replacement() -> Result<()> {
    let mut menu = profile()?;
    open_settings(&mut menu)?;
    assert!(!type_name(&mut menu, "before activation")?);
    menu.command(Command::Activate)?;
    assert!(type_name(&mut menu, "WALKER")?);
    let view = menu.ui.text_view(NAME).unwrap();
    let [x, y] = view.bounds.min;
    let size = view.glyph_size;
    let pointer = |id, phase, index| Command::Pointer {
        id,
        phase,
        position: [x + index as f32 * size, y + size],
    };
    menu.command(pointer(1, PointerPhase::Down, 1))?;
    menu.command(pointer(2, PointerPhase::Move, 6))?;
    assert_eq!(menu.ui.text_view(NAME).unwrap().caret, Some(1));
    menu.command(pointer(1, PointerPhase::Move, 4))?;
    menu.command(pointer(1, PointerPhase::Up, 4))?;
    assert_eq!(menu.ui.text_view(NAME).unwrap().selection, 1..4);
    assert!(type_name(&mut menu, "é").is_err());
    assert_eq!(menu.ui.text_view(NAME).unwrap().selection, 1..4);
    assert!(type_name(&mut menu, "INT")?);
    assert_eq!(menu.ui.text_view(NAME).unwrap().text, "WINTER");
    edit(&mut menu, TextEdit::SelectAll)?;
    type_name(&mut menu, &"x".repeat(crate::MAX_ENTRY_BYTES))?;
    type_name(&mut menu, "y")?;
    let view = menu.ui.text_view(NAME).unwrap();
    assert_eq!(view.text, "x".repeat(crate::MAX_ENTRY_BYTES));
    assert!(view.first > 0);
    edit(
        &mut menu,
        TextEdit::Move {
            motion: TextMotion::Start,
            extend: false,
        },
    )?;
    assert_eq!(menu.ui.text_view(NAME).unwrap().first, 0);
    edit(
        &mut menu,
        TextEdit::Move {
            motion: TextMotion::Right,
            extend: true,
        },
    )?;
    edit(&mut menu, TextEdit::Backspace)?;
    assert_eq!(
        menu.ui.text_view(NAME).unwrap().text.len(),
        crate::MAX_ENTRY_BYTES - 1
    );
    menu.clear_pointers();
    assert_eq!(menu.ui.text_view(NAME).unwrap().text, "");
    assert_eq!(menu.ui.text_view(NAME).unwrap().caret, None);
    assert_eq!(menu.snapshot().layer, Layer::Settings);
    Ok(())
}

#[test]
fn profile_name_preview_cancel_apply_and_failed_save_are_atomic() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let path = scratch.path().join("profile.json");
    let legacy = br#"{"version":1,"ui_scale":1.0}"#;
    fs::write(&path, legacy)?;
    let mut menu = profile()?;
    menu.configure(path.clone())?;
    assert_eq!(serde_json::to_vec(&menu.snapshot().saved)?, legacy);
    open_settings(&mut menu)?;
    menu.command(Command::Activate)?;
    type_name(&mut menu, "discard field")?;
    menu.command(Command::Back)?;
    assert!(!menu.ui.editing_text());
    assert_eq!(menu.snapshot().layer, Layer::Settings);
    menu.command(Command::Activate)?;
    type_name(&mut menu, "discard menu")?;
    edit(&mut menu, TextEdit::Commit)?;
    assert_eq!(menu.snapshot().effective.profile_name, "discard menu");
    assert!(menu.snapshot().saved.profile_name.is_empty());
    menu.command(Command::Back)?;
    assert_eq!(fs::read(&path)?, legacy);
    menu.command(Command::Activate)?;
    menu.command(Command::Activate)?;
    type_name(&mut menu, "BRASS SIGNAL")?;
    edit(&mut menu, TextEdit::Next { backwards: false })?;
    assert_eq!(menu.snapshot().focus, Some(24));
    fs::write(&path, b"broken")?;
    assert!(menu.command(Command::Activate).is_err());
    assert_eq!(menu.snapshot().effective.profile_name, "BRASS SIGNAL");
    assert!(menu.snapshot().saved.profile_name.is_empty());
    assert_eq!(fs::read(&path)?, b"broken");
    fs::write(&path, legacy)?;
    menu.command(Command::Activate)?;
    let mut reopened = profile()?;
    reopened.configure(path)?;
    assert_eq!(reopened.snapshot().saved.profile_name, "BRASS SIGNAL");
    Ok(())
}
