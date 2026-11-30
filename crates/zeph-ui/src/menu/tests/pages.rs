use super::*;

#[test]
fn named_menu_shortcut_records_the_press_and_uses_the_visible_button() -> Result<()> {
    use zeph_input::{ActionName, Binding};

    let document = Document::from_json(
        br#"{
        "schema_version": 3,
        "startup_layer": "title",
        "layers": [{"layer": "title", "focus": 1}, {"layer": "inventory"}],
        "nodes": [
            {"id": 1, "layer": "title", "kind": {"type": "button", "intent": "back"}},
            {"id": 2, "layer": "title", "menu_action": "open_inventory",
             "kind": {"type": "button", "intent": {"open_page": {"page": "inventory"}}}},
            {"id": 3, "layer": "inventory", "menu_action": "open_inventory",
             "kind": {"type": "button", "intent": "back"}}
        ]
    }"#,
    )?;
    let title = Layer::named("title")?;
    let inventory = Layer::named("inventory")?;
    let name = ActionName::new("open_inventory")?;
    let router = |key| {
        let mut map = ActionMap::default();
        map.named_actions.push(name);
        map.bindings.push(Binding {
            action: Action::Named(name),
            context: Context::Menu,
            control: Control::Keyboard(key),
            modifiers: Modifiers::default(),
        });
        Router::new(&map)
    };
    let key_event = |key, pressed| Event::Button {
        device: Device {
            kind: DeviceKind::Keyboard,
            id: 0,
        },
        control: Control::Keyboard(key),
        pressed,
        modifiers: Modifiers::default(),
    };

    let mut menu = Menu::new(document.clone())?;
    menu.layout([640.0, 360.0], [0.0; 4])?;
    let mut source = router(Key::K)?;
    menu.sync_router(&mut source)?;
    menu.record_input();
    for (hidden, disabled) in [(true, false), (false, true)] {
        menu.set_hidden(2, hidden)?;
        menu.set_disabled(2, disabled)?;
        for pressed in [true, false] {
            source.event(key_event(Key::K, pressed))?;
            assert!(menu.route_actions(&mut source)?);
            assert_eq!(menu.snapshot().layer, title);
        }
    }
    assert!(menu.drain_recorded_input().next().is_none());
    menu.set_disabled(2, false)?;
    source.event(key_event(Key::K, true))?;
    menu.route_actions(&mut source)?;
    assert_eq!(menu.snapshot().layer, inventory);
    menu.route_actions(&mut source)?;
    assert_eq!(menu.snapshot().layer, inventory);
    let recorded: Vec<_> = menu.drain_recorded_input().collect();
    let [RecordedInput::Actions { frame }] = recorded.as_slice() else {
        panic!("one activation should record one input frame");
    };
    source.event(key_event(Key::K, false))?;
    source.event(key_event(Key::K, true))?;
    menu.route_actions(&mut source)?;
    assert_eq!(
        (menu.snapshot().layer, menu.snapshot().focus),
        (title, Some(2))
    );

    let mut replay = Menu::new(document)?;
    replay.layout([640.0, 360.0], [0.0; 4])?;
    let mut rebound = router(Key::G)?;
    replay.sync_router(&mut rebound)?;
    rebound.event(key_event(Key::G, true))?;
    assert_eq!(&rebound.pending(), frame);
    assert!(replay.route_frame(frame)?);
    assert_eq!(replay.snapshot().layer, inventory);
    Ok(())
}

#[test]
fn named_pages_replace_the_visible_stack_and_restore_focus() -> Result<()> {
    let bytes = br#"{
        "schema_version": 3,
        "startup_layer": "main-menu",
        "layers": [
            {"layer": "main-menu", "focus": 2},
            {"layer": "controls", "policy": {
                "capture_pointer": true,
                "capture_navigation": true,
                "capture_gameplay": true
            }},
            {"layer": "credits"}
        ],
        "nodes": [
            {"id": 1},
            {"id": 2, "layer": "main-menu", "navigation": {"right": 3},
             "kind": {"type": "button", "intent": "back"}},
            {"id": 3, "layer": "main-menu", "layout": {"offset": [200, 0]},
             "kind": {"type": "button", "intent": {"open_page": {"page": "controls"}}}},
            {"id": 4, "layer": "controls", "layout": {"offset": [200, 0]},
             "kind": {"type": "button", "intent": {"open_page": {"page": "credits"}}}},
            {"id": 5, "layer": "credits", "navigation": {"right": 6},
             "kind": {"type": "button", "intent": "back"}},
            {"id": 6, "layer": "credits", "layout": {"offset": [200, 0]},
             "kind": {"type": "button", "intent": {"open_page": {"page": "main-menu"}}}}
        ]
    }"#;
    let document = Document::from_json(bytes)?;
    assert_eq!(
        document,
        Document::from_json(&serde_json::to_vec(&document)?)?
    );
    let main = Layer::named("main-menu")?;
    let controls = Layer::named("controls")?;
    let credits = Layer::named("credits")?;
    let mut menu = Menu::new(document)?;
    menu.layout([640.0, 360.0], [0.0; 4])?;
    assert_eq!(menu.snapshot().layer, main);
    assert_eq!(
        menu.ui()
            .items()
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    assert!(menu.is_paused());

    menu.command(Command::Navigate {
        direction: Direction::Right,
    })?;
    let position = menu.ui().items()[1].rect.center();
    menu.command(Command::Pointer {
        id: 1,
        phase: PointerPhase::Down,
        position,
    })?;
    assert!(menu.ui().captures(1));
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().layer, controls);
    assert!(!menu.is_paused());
    assert!(menu.captures_gameplay());
    assert_eq!(
        menu.ui()
            .items()
            .iter()
            .map(|item| item.id)
            .collect::<Vec<_>>(),
        [4]
    );
    assert!(!menu.ui().captures(1));
    menu.command(Command::Pointer {
        id: 1,
        phase: PointerPhase::Up,
        position,
    })?;
    assert_eq!(menu.snapshot().layer, controls);

    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().layer, credits);
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().layer, controls);
    menu.command(Command::Back)?;
    assert_eq!(
        (menu.snapshot().layer, menu.snapshot().focus),
        (main, Some(3))
    );

    menu.command(Command::Activate)?;
    menu.command(Command::Activate)?;
    menu.command(Command::Navigate {
        direction: Direction::Right,
    })?;
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().layer, main);
    menu.command(Command::Back)?;
    assert_eq!(menu.snapshot().layer, main);
    Ok(())
}

#[test]
fn named_page_references_are_validated_in_old_and_current_schema() -> Result<()> {
    let mut document = Document::from_json(br#"{
        "schema_version": 3,
        "layers": [{"layer": "credits"}],
        "nodes": [{"id": 1, "kind": {"type": "button", "intent": {"open_page": {"page": "credits"}}}}]
    }"#)?;
    document.schema_version = 2;
    assert!(document.validate().is_err());
    document.schema_version = 3;
    document.layers.clear();
    assert!(document.validate().is_err());
    document.nodes.clear();
    document.startup_layer = Layer::named("credits")?;
    assert!(document.validate().is_err());
    Ok(())
}

fn pages_with_settings() -> Result<Menu> {
    let document = Document::from_json(
        br#"{
        "schema_version": 3,
        "startup_layer": "title",
        "layers": [{"layer": "title"}, {"layer": "extras"}, {"layer": "help"}],
        "nodes": [
            {"id": 1, "layer": "title", "navigation": {"right": 2},
             "kind": {"type": "button", "intent": "back"}},
            {"id": 2, "layer": "title", "layout": {"offset": [200, 0]},
             "kind": {"type": "button", "intent": {"open_page": {"page": "extras"}}}},
            {"id": 3, "layer": "extras", "navigation": {"right": 4},
             "kind": {"type": "button", "intent": "back"}},
            {"id": 4, "layer": "extras", "layout": {"offset": [200, 0]},
             "kind": {"type": "button", "intent": "open_settings"}},
            {"id": 5, "layer": "settings", "navigation": {"right": 6, "down": 7},
             "kind": {"type": "button", "intent": "accept_settings"}},
            {"id": 6, "layer": "settings", "layout": {"offset": [200, 0]},
             "kind": {"type": "button", "intent": "cancel_settings"}},
            {"id": 7, "layer": "settings", "layout": {"offset": [0, 80]},
             "kind": {"type": "button", "intent": {"open_page": {"page": "help"}}}},
            {"id": 8, "layer": "help", "kind": {"type": "button", "intent": "open_settings"}}
        ]
    }"#,
    )?;
    let mut menu = Menu::new(document)?;
    menu.layout([640.0, 360.0], [0.0; 4])?;
    Ok(menu)
}

#[test]
fn named_page_settings_accept_and_back_restore_the_opening_page_and_focus() -> Result<()> {
    let mut menu = pages_with_settings()?;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings.json");
    menu.configure(path.clone())?;
    let mut router = Router::new(&ActionMap::default())?;
    let press = |menu: &mut Menu, router: &mut Router, key| -> Result<()> {
        for pressed in [true, false] {
            router.event(Event::Button {
                device: Device {
                    kind: DeviceKind::Keyboard,
                    id: 0,
                },
                control: Control::Keyboard(key),
                pressed,
                modifiers: Modifiers::default(),
            })?;
            assert!(menu.route_actions(router)?);
        }
        Ok(())
    };
    let extras = Layer::named("extras")?;
    let title = Layer::named("title")?;
    menu.sync_router(&mut router)?;
    for key in [Key::ArrowRight, Key::Enter, Key::ArrowRight, Key::Enter] {
        press(&mut menu, &mut router, key)?;
    }
    assert_eq!(menu.snapshot().layer, Layer::Settings);
    menu.command(Command::SetScale { value: 1.25 })?;
    menu.request_confirmation()?;
    assert_eq!(menu.snapshot().layer, Layer::Confirm);
    press(&mut menu, &mut router, Key::Escape)?;
    assert_eq!(menu.snapshot().layer, Layer::Settings);
    assert_eq!(menu.snapshot().effective.ui_scale, 1.25);
    press(&mut menu, &mut router, Key::Escape)?;
    let snapshot = menu.snapshot();
    assert_eq!((snapshot.layer, snapshot.focus), (extras, Some(4)));
    assert_eq!(snapshot.effective.ui_scale, 1.0);
    assert!(!path.exists());

    press(&mut menu, &mut router, Key::Enter)?;
    menu.command(Command::SetScale { value: 1.125 })?;
    press(&mut menu, &mut router, Key::Enter)?;
    let snapshot = menu.snapshot();
    assert_eq!((snapshot.layer, snapshot.focus), (extras, Some(4)));
    assert_eq!(snapshot.saved.ui_scale, 1.125);
    assert_eq!(Settings::load(&path)?.ui_scale, 1.125);
    press(&mut menu, &mut router, Key::Escape)?;
    let snapshot = menu.snapshot();
    assert_eq!((snapshot.layer, snapshot.focus), (title, Some(2)));
    Ok(())
}

#[test]
fn named_page_settings_cancel_restores_the_pointer_opener_when_available() -> Result<()> {
    let mut menu = pages_with_settings()?;
    menu.command(Command::Navigate {
        direction: Direction::Right,
    })?;
    menu.command(Command::Activate)?;
    let extras = Layer::named("extras")?;
    let open_settings = menu.ui().item(4).unwrap().rect.center();
    let other_button = menu.ui().item(3).unwrap().rect.center();
    for (id, phase, position) in [
        (1, PointerPhase::Down, open_settings),
        (2, PointerPhase::Down, other_button),
        (1, PointerPhase::Up, open_settings),
    ] {
        assert!(menu.command(Command::Pointer {
            id,
            phase,
            position,
        })?);
    }
    assert_eq!(menu.snapshot().layer, Layer::Settings);
    assert!(!menu.ui().captures(2));
    menu.command(Command::SetScale { value: 0.875 })?;
    menu.command(Command::Navigate {
        direction: Direction::Right,
    })?;
    menu.command(Command::Activate)?;
    let snapshot = menu.snapshot();
    assert_eq!((snapshot.layer, snapshot.focus), (extras, Some(4)));
    assert_eq!(snapshot.effective.ui_scale, 1.0);

    menu.command(Command::Activate)?;
    menu.set_hidden(4, true)?;
    menu.command(Command::Back)?;
    let snapshot = menu.snapshot();
    assert_eq!((snapshot.layer, snapshot.focus), (extras, Some(3)));
    Ok(())
}

#[test]
fn named_settings_link_can_return_to_the_existing_draft() -> Result<()> {
    let mut menu = pages_with_settings()?;
    for _ in 0..2 {
        menu.command(Command::Navigate {
            direction: Direction::Right,
        })?;
        menu.command(Command::Activate)?;
    }
    menu.command(Command::SetScale { value: 1.25 })?;
    menu.command(Command::Navigate {
        direction: Direction::Down,
    })?;
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().layer, Layer::named("help")?);
    assert!(menu.is_previewing_settings());
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().layer, Layer::Settings);
    assert_eq!(menu.snapshot().effective.ui_scale, 1.25);
    menu.command(Command::Back)?;
    assert_eq!(menu.snapshot().layer, Layer::named("extras")?);
    assert!(!menu.is_previewing_settings());
    menu.command(Command::Back)?;
    assert_eq!(menu.snapshot().layer, Layer::named("title")?);
    Ok(())
}
