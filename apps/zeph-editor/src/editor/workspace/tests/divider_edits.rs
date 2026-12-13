use super::*;

#[test]
fn temporary_dock_constraints_do_not_overwrite_saved_dividers() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut layout, error) = Layout::load(dir.path());
    assert!(error.is_none());
    let mut preferred = layout.snapshot()?;
    preferred["root"]["fraction"] = 0.79.into();
    layout.apply_snapshot(preferred)?;
    assert!(layout.save_if_changed()?);
    let original = layout.snapshot()?;
    let ctx = egui::Context::default();
    let settle = |layout: &mut Layout, size| {
        for _ in 0..5 {
            let _ = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| show_docks(ui, layout, &mut TestTabs::default()),
            );
        }
        [
            Panel::Console,
            Panel::Hierarchy,
            Panel::Inspector,
            Panel::Viewport,
        ]
        .map(|panel| {
            let path = layout.docks.find_tab(&panel).unwrap().node_path();
            layout.docks[path].rect().unwrap()
        })
    };
    let wide = settle(&mut layout, vec2(940.0, 706.0));
    let compact = settle(&mut layout, vec2(470.0, 300.0));
    assert!(compact[0].height() >= 92.0 && compact[1].width() >= 92.0);
    assert_eq!(layout.snapshot()?, original);
    assert!(!layout.save_if_changed()?);
    assert_eq!(settle(&mut layout, vec2(940.0, 706.0)), wide);
    assert!(!layout.save_if_changed()?);
    let (reopened, error) = Layout::load(dir.path());
    assert!(error.is_none());
    assert_eq!(reopened.snapshot()?, original);
    Ok(())
}

#[test]
fn compact_dock_edits_only_change_the_target_divider() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut layout, error) = Layout::load(dir.path());
    assert!(error.is_none());
    let mut expected = layout.snapshot()?;
    let ctx = egui::Context::default();
    let mut time = 0.0;
    let mut frame = |layout: &mut Layout, events, modifiers| {
        time += 1.0 / 30.0;
        let _ = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(470.0, 300.0))),
                time: Some(time),
                events,
                modifiers,
                ..Default::default()
            },
            |ui| show_docks(ui, layout, &mut TestTabs::default()),
        );
    };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let separator = |layout: &Layout| {
        let path = layout.docks.find_tab(&Panel::Console).unwrap().node_path();
        let top = layout.docks[path].rect().unwrap().top();
        Pos2::new(280.0, top - theme::SPLITTER_WIDTH * 0.5)
    };
    for _ in 0..5 {
        frame(&mut layout, vec![], Modifiers::NONE);
    }
    let start = separator(&layout);
    let target = start - vec2(0.0, 24.0);
    for event in [
        Event::PointerMoved(start),
        button(start, true),
        Event::PointerMoved(target),
        button(target, false),
    ] {
        frame(&mut layout, vec![event], Modifiers::NONE);
    }
    frame(&mut layout, vec![], Modifiers::NONE);
    let dragged = separator(&layout);
    assert!(
        (dragged.y - target.y).abs() <= 1.0,
        "{dragged:?} vs {target:?}"
    );
    expected["root"]["fraction"] = layout.snapshot()?["root"]["fraction"].clone();
    assert_eq!(layout.snapshot()?, expected);
    assert!(layout.save_if_changed()?);
    assert_eq!(Layout::load(dir.path()).0.snapshot()?, expected);
    for _ in 0..2 {
        frame(&mut layout, vec![button(dragged, true)], Modifiers::NONE);
        frame(&mut layout, vec![button(dragged, false)], Modifiers::NONE);
    }
    expected["root"]["fraction"] = 0.5.into();
    assert_eq!(layout.snapshot()?, expected);
    frame(&mut layout, vec![], Modifiers::NONE);
    let centered = separator(&layout);
    let separator_focused = || {
        ctx.memory(|m| m.focused())
            .and_then(|id| ctx.read_response(id))
            .is_some_and(|response| response.rect.contains(centered))
    };
    for _ in 0..32 {
        if separator_focused() {
            break;
        }
        let tab = |pressed| Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(&mut layout, vec![tab(true), tab(false)], Modifiers::NONE);
    }
    assert!(separator_focused());
    let key = Event::Key {
        key: egui::Key::ArrowDown,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::SHIFT,
    };
    frame(&mut layout, vec![key], Modifiers::SHIFT);
    frame(&mut layout, vec![], Modifiers::NONE);
    assert_eq!(separator(&layout).y, centered.y + 16.0);
    expected["root"]["fraction"] = layout.snapshot()?["root"]["fraction"].clone();
    assert_eq!(layout.snapshot()?, expected);
    Ok(())
}

#[test]
fn double_click_at_exact_pane_minima_resets_the_saved_fraction() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut layout, _) = Layout::load(dir.path());
    layout.docks = DockState::new(vec![Panel::Project]);
    layout
        .docks
        .main_surface_mut()
        .split_below(NodeIndex::root(), 0.7, vec![Panel::Hierarchy]);
    let ctx = egui::Context::default();
    let point = Pos2::new(220.0, dividers::MIN_PANE);
    let mut time = 0.0;
    let mut frame = |layout: &mut Layout, events| {
        time += 1.0 / 30.0;
        let _ = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    vec2(400.0, 2.0 * dividers::MIN_PANE),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| show_docks(ui, layout, &mut TestTabs::default()),
        );
    };
    for _ in 0..4 {
        frame(&mut layout, vec![Event::PointerMoved(point)]);
    }
    assert!(layout.snapshot()?["root"]["fraction"].as_f64().unwrap() > 0.69);
    for pressed in [true, false, true, false] {
        frame(
            &mut layout,
            vec![Event::PointerButton {
                pos: point,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
        );
    }
    assert_eq!(layout.snapshot()?["root"]["fraction"], 0.5);
    Ok(())
}

#[test]
fn docking_a_tab_beside_its_neighbor_does_not_transfer_divider_preferences() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut layout, _) = Layout::load(dir.path());
    layout.docks = DockState::new(vec![Panel::Project, Panel::Hierarchy]);
    layout
        .docks
        .main_surface_mut()
        .split_right(NodeIndex::root(), 0.2, vec![Panel::Inspector]);
    let preferred = layout.snapshot()?["root"]["fraction"].clone();
    let ctx = egui::Context::default();
    let mut time = 0.0;
    let mut frame = |layout: &mut Layout, events| {
        time += 1.0 / 30.0;
        let _ = ctx.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300.0, 300.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| show_docks(ui, layout, &mut TestTabs::default()),
        );
    };
    for _ in 0..4 {
        frame(&mut layout, vec![]);
    }
    let first = Pos2::new(25.0, 12.0);
    let target = Pos2::new(134.0, 150.0);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(&mut layout, vec![Event::PointerMoved(first)]);
    frame(&mut layout, vec![button(first, true)]);
    frame(
        &mut layout,
        vec![Event::PointerMoved(first + vec2(0.0, 20.0))],
    );
    frame(&mut layout, vec![Event::PointerMoved(target)]);
    frame(&mut layout, vec![]);
    frame(&mut layout, vec![button(target, false)]);
    frame(&mut layout, vec![]);
    let saved = layout.snapshot()?;
    let root = &saved["root"];
    assert_eq!(root["first"]["panels"][0], "hierarchy", "{saved}");
    assert_eq!(root["second"]["first"]["panels"][0], "project", "{saved}");
    assert_eq!(root["second"]["second"]["panels"][0], "inspector");
    assert_eq!(root["second"]["fraction"], 0.5);
    assert_eq!(root["fraction"], preferred);
    assert!(layout.save_if_changed()?);
    assert_eq!(Layout::load(dir.path()).0.snapshot()?, saved);
    Ok(())
}
