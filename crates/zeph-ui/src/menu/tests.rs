use zeph_input::{ActionMap, Control, Device, DeviceKind, Key, Modifiers};

use super::*;

mod pages;
mod scaling;
mod text_entry;

fn workshop() -> Result<Menu> {
    let bytes = include_bytes!("../../../../projects/showcase/assets/ui/workshop.json");
    let mut menu = Menu::new(Document::from_json(bytes)?)?;
    menu.layout([960.0, 600.0], [0.0; 4])?;
    Ok(menu)
}

fn open_settings(menu: &mut Menu) -> Result<()> {
    menu.command(Command::Pause)?;
    menu.command(Command::Navigate {
        direction: Direction::Down,
    })?;
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().layer, Layer::Settings);
    assert_eq!(menu.snapshot().focus, Some(23));
    Ok(())
}

#[test]
fn host_buttons_use_the_existing_focus_and_preserve_the_origin_layer() -> Result<()> {
    let bytes = include_bytes!("../../../../projects/showcase/assets/ui/player-settings.json");
    let mut menu = Menu::new(Document::from_json(bytes)?)?;
    menu.layout([960.0, 600.0], [0.0; 4])?;
    open_settings(&mut menu)?;
    menu.command(Command::Activate)?;
    assert!(menu.drain_host_actions().is_empty());

    menu.enable_host_actions();
    menu.command(Command::Activate)?;
    menu.request_confirmation()?;
    assert_eq!(menu.snapshot().layer, Layer::Confirm);
    assert_eq!(menu.snapshot().focus, Some(44));
    menu.command(Command::Activate)?;
    assert_eq!(
        menu.drain_host_actions(),
        [
            (Layer::Settings, AssetId::parse("settings/display")?),
            (Layer::Confirm, AssetId::parse("settings/revert")?),
        ]
    );
    menu.close_confirmation()?;
    assert_eq!(menu.snapshot().layer, Layer::Settings);
    Ok(())
}

#[test]
fn button_action_list_is_queued_in_order_as_a_whole() -> Result<()> {
    let first = AssetId::parse("widget/show/inventory")?;
    let second = AssetId::parse("ui-signal/opened")?;
    let mut document = Document::from_json(
        br#"{
        "schema_version":3,"startup_layer":"pause","nodes":[
            {"id":1,"layer":"pause","kind":{"type":"button","intent":{"action_list":{
                "actions":["widget/show/inventory","ui-signal/opened","widget/show/inventory"]}}}}
        ]}"#,
    )?;
    let mut menu = Menu::new(document.clone())?;
    menu.layout([640.0, 480.0], [0.0; 4])?;
    menu.allow_host_actions([first.clone()]);
    menu.command(Command::Activate)?;
    assert!(menu.drain_host_actions().is_empty());
    menu.allow_host_actions([second.clone()]);
    for _ in 0..5 {
        menu.command(Command::Activate)?;
    }
    assert!(menu.command(Command::Activate).is_err());
    let expected = [
        (Layer::Pause, first.clone()),
        (Layer::Pause, second),
        (Layer::Pause, first.clone()),
    ];
    let queued = menu.drain_host_actions();
    assert_eq!(queued.len(), 15);
    let (groups, _) = queued.as_chunks::<3>();
    assert!(groups.iter().all(|chunk| *chunk == expected));

    let Widget::Button {
        intent: Intent::ActionList { actions },
    } = &mut document.nodes[0].kind
    else {
        unreachable!()
    };
    actions.resize(crate::MAX_BUTTON_ACTIONS + 1, first);
    assert!(Menu::new(document).is_err());
    Ok(())
}

#[test]
fn title_startup_keeps_the_menu_active_and_restores_focus_after_settings() -> Result<()> {
    let bytes = include_bytes!("../../../../projects/showcase/assets/ui/title-screen.json");
    for extent in [[640.0, 480.0], [960.0, 600.0]] {
        let mut menu = Menu::new(Document::from_json(bytes)?)?;
        menu.enable_host_actions();
        menu.layout(extent, [0.0; 4])?;
        assert_eq!(menu.snapshot().layer, Layer::Pause);
        assert_eq!(menu.snapshot().focus, Some(4));
        assert!(menu.captures_gameplay());
        menu.command(Command::Back)?;
        assert_eq!(menu.snapshot().layer, Layer::Pause);
        menu.command(Command::Activate)?;
        assert_eq!(
            menu.drain_host_actions(),
            [(Layer::Pause, AssetId::parse("scene/start/player-settings")?)]
        );
        menu.command(Command::Navigate {
            direction: Direction::Down,
        })?;
        assert_eq!(menu.snapshot().focus, Some(5));
        menu.command(Command::Activate)?;
        assert_eq!(menu.snapshot().layer, Layer::Settings);
        menu.command(Command::Back)?;
        assert_eq!(menu.snapshot().layer, Layer::Pause);
        assert_eq!(menu.snapshot().focus, Some(5));
        assert!(menu.drain_host_actions().is_empty());
    }
    Ok(())
}

#[test]
fn scroll_panel_reveals_keyboard_focus_without_activating_clipped_controls() -> Result<()> {
    let bytes = include_bytes!("../../../../projects/showcase/assets/ui/scroll-panels.json");
    let mut menu = Menu::new(Document::from_json(bytes)?)?;
    menu.layout([960.0, 600.0], [0.0; 4])?;
    open_settings(&mut menu)?;
    let rectangle = |menu: &Menu, id| {
        menu.ui()
            .items()
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.rect)
    };
    let footer = rectangle(&menu, 24);
    let panel = menu.ui().scroll_panel(28).unwrap();
    assert_eq!((panel.offset, panel.maximum), (0.0, 56.0));
    assert!(rectangle(&menu, 27).is_none());

    menu.command(Command::Navigate {
        direction: Direction::Down,
    })?;
    assert_eq!(menu.snapshot().focus, Some(27));
    assert_eq!(menu.ui().scroll_panel(28).unwrap().offset, 56.0);
    assert_eq!(rectangle(&menu, 24), footer);
    menu.command(Command::Scroll {
        position: panel.viewport.center(),
        rows: -2.0,
    })?;
    assert!(rectangle(&menu, 27).is_none());
    menu.command(Command::Activate)?;
    assert!(menu.snapshot().effective.control_hints);
    let position = rectangle(&menu, 27).unwrap().center();
    assert_eq!(menu.ui().hit_test(position), Some(27));

    let pointer = |id, phase, position| Command::Pointer {
        id,
        phase,
        position,
    };
    let below = [position[0], position[1] + 45.0];
    menu.command(pointer(1, PointerPhase::Down, position))?;
    menu.command(pointer(2, PointerPhase::Up, position))?;
    menu.command(pointer(1, PointerPhase::Move, below))?;
    menu.command(pointer(1, PointerPhase::Up, below))?;
    assert_eq!(menu.ui().scroll_panel(28).unwrap().offset, 11.0);
    assert!(menu.snapshot().effective.control_hints);
    assert_eq!(rectangle(&menu, 24), footer);
    menu.command(Command::Navigate {
        direction: Direction::Down,
    })?;
    assert_eq!(menu.snapshot().focus, Some(24));
    menu.command(Command::Navigate {
        direction: Direction::Up,
    })?;
    assert_eq!(menu.snapshot().focus, Some(27));
    menu.command(Command::Activate)?;
    assert!(!menu.snapshot().effective.control_hints);
    menu.command(Command::Back)?;
    assert!(menu.snapshot().effective.control_hints);
    Ok(())
}

fn presets() -> Result<Menu> {
    let bytes = include_bytes!("../../../../projects/showcase/assets/ui/presets.json");
    let mut menu = Menu::new(Document::from_json(bytes)?)?;
    menu.layout([640.0, 360.0], [8.0; 4])?;
    Ok(menu)
}

#[test]
fn presets_scroll_reveal_choose_and_cancel_without_changing_other_settings() -> Result<()> {
    let mut menu = presets()?;
    open_settings(&mut menu)?;
    let rows = menu.ui().choice_rows(23).unwrap();
    assert_eq!(
        (rows.first, rows.active, rows.selected, rows.visible.len()),
        (0, 2, Some(2), 4)
    );
    let center = rows.bounds.center();
    let paint = menu.ui().paint_revision();
    assert!(menu.command(Command::Scroll {
        position: center,
        rows: 0.6
    })?);
    assert_eq!(paint, menu.ui().paint_revision());
    assert!(menu.command(Command::Scroll {
        position: center,
        rows: 0.6
    })?);
    assert_eq!(menu.ui().choice_rows(23).unwrap().first, 1);
    assert_eq!(menu.snapshot().effective.ui_scale, 1.0);
    let layout_revision = menu.ui().layout_revision();
    for _ in 0..4 {
        menu.command(Command::Navigate {
            direction: Direction::Down,
        })?;
    }
    let rows = menu.ui().choice_rows(23).unwrap();
    assert_eq!((rows.first, rows.active, rows.selected), (3, 6, Some(2)));
    assert_eq!(menu.ui().layout_revision(), layout_revision);
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().effective.ui_scale, 1.5);
    assert_eq!(menu.snapshot().saved.ui_scale, 1.0);
    menu.command(Command::Back)?;
    menu.command(Command::Activate)?;
    assert_eq!(menu.ui().choice_rows(23).unwrap().selected, Some(2));
    let rows = menu.ui().choice_rows(23).unwrap();
    let point = rows.row_bounds(2).center();
    let pointer = |id, phase, position| Command::Pointer {
        id,
        phase,
        position,
    };
    let released = [point[0], point[1] - rows.row_height()];
    menu.command(pointer(1, PointerPhase::Down, point))?;
    menu.command(pointer(2, PointerPhase::Up, point))?;
    assert_eq!(menu.snapshot().effective.ui_scale, 1.0);
    menu.command(pointer(1, PointerPhase::Move, released))?;
    menu.command(pointer(1, PointerPhase::Up, released))?;
    assert_eq!(menu.ui().choice_rows(23).unwrap().first, 3);
    assert_eq!(menu.snapshot().effective.ui_scale, 1.0);
    let last = menu.ui().choice_rows(23).unwrap().row_bounds(3).center();
    menu.command(pointer(2, PointerPhase::Down, last))?;
    menu.command(pointer(2, PointerPhase::Up, last))?;
    menu.command(Command::Navigate {
        direction: Direction::Right,
    })?;
    assert_eq!(menu.snapshot().focus, Some(24));
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().saved.ui_scale, 1.5);
    assert!(menu.snapshot().saved.control_hints);
    Ok(())
}

#[test]
fn large_preset_list_retains_four_visible_rows_and_rejects_bad_choices() -> Result<()> {
    let mut document = presets()?.ui().document().clone();
    let node = document
        .nodes
        .iter_mut()
        .find(|node| node.id == 23)
        .unwrap();
    node.choices = (0..128)
        .map(|index| crate::Choice {
            label: format!("PRESET {index}"),
            value: 0.75 + index as f32 * 0.005,
        })
        .collect();
    let mut menu = Menu::new(document.clone())?;
    menu.layout([640.0, 360.0], [8.0; 4])?;
    open_settings(&mut menu)?;
    let point = menu.ui().choice_rows(23).unwrap().bounds.center();
    menu.command(Command::Scroll {
        position: point,
        rows: 400.0,
    })?;
    let rows = menu.ui().choice_rows(23).unwrap();
    assert_eq!((rows.first, rows.total, rows.visible.len()), (124, 128, 4));
    assert_eq!(rows.visible[3].label, "PRESET 127");
    let node = document
        .nodes
        .iter_mut()
        .find(|node| node.id == 23)
        .unwrap();
    node.choices[1].value = node.choices[0].value;
    assert!(Menu::validate_document(&document).is_err());
    Ok(())
}

#[test]
fn control_hints_toggle_owns_release_and_previews_cancel_apply_and_reopen() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("settings.json");
    let legacy = br#"{"version":1,"ui_scale":1.0}"#;
    fs::write(&path, legacy)?;
    let hints_visible = |menu: &Menu| menu.ui().items().iter().any(|item| item.id == 4);
    let mut menu = workshop()?;
    menu.configure(path.clone())?;
    assert_eq!(serde_json::to_vec(&menu.snapshot().saved)?, legacy);
    assert!(hints_visible(&menu));
    assert!(
        menu.command(Command::SetToggle {
            setting: ToggleSetting::ControlHints,
            checked: false,
        })
        .is_err()
    );

    open_settings(&mut menu)?;
    let center = menu
        .ui()
        .items()
        .iter()
        .find(|item| item.id == 27)
        .unwrap()
        .rect
        .center();
    let pointer = |id, phase, position| Command::Pointer {
        id,
        phase,
        position,
    };
    menu.command(pointer(1, PointerPhase::Down, center))?;
    menu.command(pointer(2, PointerPhase::Up, center))?;
    assert!(hints_visible(&menu));
    menu.command(pointer(1, PointerPhase::Up, [1.0, 1.0]))?;
    assert!(hints_visible(&menu));
    menu.command(pointer(1, PointerPhase::Down, center))?;
    menu.command(pointer(1, PointerPhase::Up, center))?;
    assert_eq!(menu.snapshot().focus, Some(27));
    assert!(!menu.snapshot().effective.control_hints);
    assert!(menu.snapshot().saved.control_hints);
    assert!(!hints_visible(&menu));
    menu.command(Command::Back)?;
    assert!(hints_visible(&menu));
    assert_eq!(fs::read(&path)?, legacy);

    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().focus, Some(27));
    menu.command(Command::Activate)?;
    menu.command(Command::SetScale { value: 1.25 })?;
    menu.command(Command::Navigate {
        direction: Direction::Up,
    })?;
    menu.command(Command::Activate)?;
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().effective.ui_scale, 1.0);
    assert!(!menu.snapshot().effective.control_hints);
    for _ in 0..2 {
        menu.command(Command::Navigate {
            direction: Direction::Up,
        })?;
    }
    assert_eq!(menu.snapshot().focus, Some(24));
    menu.command(Command::Activate)?;
    assert!(!Settings::load(&path)?.control_hints);
    let mut reopened = workshop()?;
    reopened.configure(path)?;
    assert!(!hints_visible(&reopened));
    Ok(())
}

#[test]
fn nested_reset_can_cancel_and_accept_writes_a_reopenable_settings_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("settings.json");
    let mut menu = workshop()?;
    menu.configure(path.clone())?;
    open_settings(&mut menu)?;
    menu.command(Command::SetScale { value: 1.25 })?;
    for _ in 0..3 {
        menu.command(Command::Navigate {
            direction: Direction::Down,
        })?;
    }
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().layer, Layer::Confirm);
    assert_eq!(menu.snapshot().focus, Some(34));
    menu.command(Command::Back)?;
    assert_eq!(menu.snapshot().focus, Some(26));
    assert_eq!(menu.snapshot().effective.ui_scale, 1.25);
    menu.command(Command::Activate)?;
    menu.command(Command::Activate)?;
    assert_eq!(menu.snapshot().layer, Layer::Settings);
    assert_eq!(menu.snapshot().effective.ui_scale, 1.0);
    menu.command(Command::Back)?;
    assert_eq!(menu.snapshot().focus, Some(15));
    assert!(!path.exists());

    menu.command(Command::Activate)?;
    menu.command(Command::Navigate {
        direction: Direction::Up,
    })?;
    menu.command(Command::Navigate {
        direction: Direction::Up,
    })?;
    menu.command(Command::Navigate {
        direction: Direction::Up,
    })?;
    menu.command(Command::SetScale { value: 1.125 })?;
    menu.command(Command::Navigate {
        direction: Direction::Down,
    })?;
    assert_eq!(menu.snapshot().focus, Some(24));
    menu.command(Command::Activate)?;
    assert_eq!(Settings::load(&path)?.ui_scale, 1.125);
    let mut reopened = workshop()?;
    reopened.configure(path)?;
    assert_eq!(reopened.snapshot().effective.ui_scale, 1.125);
    Ok(())
}

#[test]
fn failed_settings_save_keeps_the_preview_and_can_cancel() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("settings.json");
    let mut menu = workshop()?;
    menu.configure(path.clone())?;
    fs::create_dir(&path)?;
    open_settings(&mut menu)?;
    menu.command(Command::SetScale { value: 1.25 })?;
    menu.command(Command::Navigate {
        direction: Direction::Down,
    })?;
    assert!(menu.command(Command::Activate).is_err());
    assert_eq!(menu.snapshot().layer, Layer::Settings);
    assert_eq!(menu.snapshot().effective.ui_scale, 1.25);
    assert_eq!(menu.snapshot().saved.ui_scale, 1.0);
    menu.command(Command::Back)?;
    assert_eq!(menu.snapshot().effective.ui_scale, 1.0);
    assert!(path.is_dir());
    Ok(())
}

#[test]
fn malformed_settings_remain_intact_and_apply_reports_the_failure() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("settings.json");
    let original = br#"{"version":99,"ui_scale":1.25}"#;
    fs::write(&path, original)?;
    let mut menu = workshop()?;
    assert!(menu.configure(path.clone()).is_err());
    open_settings(&mut menu)?;
    menu.command(Command::SetScale { value: 1.125 })?;
    menu.command(Command::Navigate {
        direction: Direction::Down,
    })?;
    assert!(menu.command(Command::Activate).is_err());
    assert_eq!(fs::read(path)?, original);
    assert_eq!(menu.snapshot().layer, Layer::Settings);
    assert_eq!(menu.snapshot().saved.ui_scale, 1.0);
    Ok(())
}

#[test]
fn scale_drag_keeps_press_time_mapping_and_duplicate_hud_contacts_are_consumed() -> Result<()> {
    let mut menu = workshop()?;
    let pause = menu
        .ui()
        .items()
        .iter()
        .find(|item| item.id == 5)
        .unwrap()
        .rect
        .center();
    let send = |menu: &mut Menu, id, phase, position| {
        menu.command(Command::Pointer {
            id,
            phase,
            position,
        })
    };
    assert!(send(&mut menu, 10, PointerPhase::Down, pause)?);
    assert!(send(&mut menu, 11, PointerPhase::Down, pause)?);
    assert!(!menu.ui().captures(11));
    send(&mut menu, 11, PointerPhase::Up, pause)?;
    assert_eq!(menu.snapshot().layer, Layer::Hud);
    send(&mut menu, 10, PointerPhase::Up, pause)?;
    assert_eq!(menu.snapshot().layer, Layer::Pause);
    menu.command(Command::Navigate {
        direction: Direction::Down,
    })?;
    menu.command(Command::Activate)?;

    let position = [
        560.0,
        menu.ui()
            .items()
            .iter()
            .find(|item| item.id == 23)
            .unwrap()
            .rect
            .center()[1],
    ];
    send(&mut menu, 10, PointerPhase::Down, position)?;
    let preview = menu.snapshot().effective.ui_scale;
    assert_eq!(preview, 1.375);
    menu.layout([960.0, 600.0], [0.0; 4])?;
    send(&mut menu, 10, PointerPhase::Up, position)?;
    assert_eq!(menu.snapshot().effective.ui_scale, preview);
    Ok(())
}

#[test]
fn pause_consumes_actions_and_requires_a_held_direction_to_be_released() -> Result<()> {
    let mut menu = workshop()?;
    let mut router = Router::new(&ActionMap::default())?;
    let button = |key, pressed| Event::Button {
        device: Device {
            kind: DeviceKind::Keyboard,
            id: 0,
        },
        control: Control::Keyboard(key),
        pressed,
        modifiers: Modifiers::default(),
    };
    router.event(button(Key::D, true))?;
    assert!(!menu.route_actions(&mut router)?);
    assert!(router.next_tick().players[0].held(Action::MoveRight));
    router.event(button(Key::Escape, true))?;
    assert!(menu.route_actions(&mut router)?);
    assert!(menu.is_paused());
    assert_eq!(router.pending().context, Context::Menu);
    assert!(!router.pending().players[0].held(Action::MoveRight));
    assert!(menu.route_actions(&mut router)?);
    assert!(menu.is_paused());

    router.event(button(Key::Escape, false))?;
    router.event(button(Key::Escape, true))?;
    assert!(menu.route_actions(&mut router)?);
    assert!(!menu.is_paused());
    assert_eq!(router.pending().context, Context::Gameplay);
    assert!(!router.pending().players[0].held(Action::MoveRight));
    router.event(button(Key::D, false))?;
    router.event(button(Key::D, true))?;
    assert!(!menu.route_actions(&mut router)?);
    assert!(router.next_tick().players[0].held(Action::MoveRight));
    Ok(())
}

#[test]
fn disconnect_cancels_an_undelivered_controller_confirm() -> Result<()> {
    let mut menu = workshop()?;
    let mut router = Router::new(&ActionMap::default())?;
    menu.command(Command::Pause)?;
    menu.sync_router(&mut router)?;
    let device = Device {
        kind: DeviceKind::Gamepad,
        id: 2,
    };
    router.event(Event::Button {
        device,
        control: Control::Gamepad(zeph_input::GamepadControl::Confirm),
        pressed: true,
        modifiers: Modifiers::default(),
    })?;
    router.event(Event::Disconnect { device })?;
    assert!(router.pending().players[0].released(Action::Confirm));
    menu.route_actions(&mut router)?;
    assert_eq!(menu.snapshot().layer, Layer::Pause);
    assert_eq!(menu.snapshot().focus, Some(14));
    Ok(())
}
