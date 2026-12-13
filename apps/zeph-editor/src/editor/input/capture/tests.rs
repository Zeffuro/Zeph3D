use super::*;
use zeph_input::{Action, ActionMap, Binding, Context, InputFrame, TouchControl};

fn synthetic_capture() -> Capture {
    Capture {
        use_synthetic_input: true,
        ..Capture::default()
    }
}

fn touch(device: u64, phase: egui::TouchPhase, pos: egui::Pos2) -> egui::Event {
    egui::Event::Touch {
        device_id: egui::TouchDeviceId(device),
        id: egui::TouchId(1),
        phase,
        pos,
        force: None,
    }
}

fn touch_play_map() -> ActionMap {
    let mut map = ActionMap::default();
    for (context, action, control) in [
        (
            Context::Gameplay,
            Action::Ability,
            Control::Touch(TouchControl::Tap),
        ),
        (
            Context::Menu,
            Action::Confirm,
            Control::Touch(TouchControl::Tap),
        ),
        (
            Context::Gameplay,
            Action::Interact,
            Control::Mouse(MouseControl::Left),
        ),
        (
            Context::Gameplay,
            Action::Jump,
            Control::Mouse(MouseControl::Middle),
        ),
    ] {
        map.bindings.push(Binding {
            action,
            context,
            control,
            modifiers: Modifiers::default(),
        });
    }
    map
}

fn touch_play_frame(
    ctx: &egui::Context,
    capture: &mut Capture,
    router: &mut Router,
    mut menu: Option<&mut Menu>,
    focused: bool,
    events: Vec<egui::Event>,
) -> bool {
    let mut primary_consumed = false;
    let _ = ctx.run_ui(
        egui::RawInput {
            focused,
            events,
            ..Default::default()
        },
        |ui| {
            let dimensions = [400.0, 200.0];
            let game_rect = egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(dimensions[0], dimensions[1]),
            );
            let response =
                ui.interact(game_rect, egui::Id::new("touch-play"), egui::Sense::click());
            let (_, mouse_use) = capture
                .sample(
                    router,
                    &response,
                    MenuTarget::Menu(menu.as_deref_mut()),
                    dimensions,
                    false,
                )
                .unwrap();
            primary_consumed = mouse_use.button(egui::PointerButton::Primary);
        },
    );
    primary_consumed
}

#[test]
fn touch_play_keeps_diagonal_drag_and_pulses_tap_once() -> Result<()> {
    use egui::TouchPhase::{End, Move, Start};

    let map = touch_play_map();
    let mut router = Router::new(&map)?;
    let mut capture = synthetic_capture();
    let ctx = egui::Context::default();
    let origin = egui::pos2(80.0, 80.0);
    let mut step = |events| {
        let primary_consumed =
            touch_play_frame(&ctx, &mut capture, &mut router, None, true, events);
        let [actions, ..] = router.next_tick().players;
        (actions, primary_consumed)
    };
    let (actions, _) = step(vec![
        touch(1, Start, origin),
        touch(2, End, origin),
        touch(1, Move, egui::pos2(115.0, 40.0)),
    ]);
    assert!(actions.held(Action::MoveRight));
    assert!(actions.held(Action::MoveForward));
    assert!(!actions.pressed(Action::Ability));
    let (actions, _) = step(vec![touch(1, End, origin)]);
    assert!(actions.released(Action::MoveRight));
    assert!(actions.released(Action::MoveForward));
    assert!(!actions.pressed(Action::Ability));

    let pointer = |button, pressed| egui::Event::PointerButton {
        pos: origin,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let events = vec![
        touch(1, Start, origin),
        egui::Event::PointerMoved(origin),
        pointer(egui::PointerButton::Primary, true),
        touch(1, End, origin),
        pointer(egui::PointerButton::Primary, false),
        egui::Event::PointerGone,
    ];
    assert!(!touch_play_frame(
        &egui::Context::default(),
        &mut synthetic_capture(),
        &mut Router::new(&ActionMap::default())?,
        None,
        true,
        events.clone(),
    ));
    assert!(
        step(vec![
            egui::Event::PointerMoved(origin),
            pointer(egui::PointerButton::Middle, true),
        ])
        .0
        .held(Action::Jump)
    );
    let mut events = events;
    events.insert(3, pointer(egui::PointerButton::Middle, false));
    let (actions, primary_consumed) = step(events);
    assert!(primary_consumed);
    assert!(actions.pressed(Action::Ability));
    assert!(actions.released(Action::Ability));
    assert!(!actions.held(Action::Ability));
    assert!(actions.released(Action::Jump));
    assert!(!actions.pressed(Action::Interact));
    assert!(!step(vec![touch(1, End, origin)]).0.pressed(Action::Ability));
    Ok(())
}

#[test]
fn touch_play_discards_focus_loss_and_menu_owned_taps() -> Result<()> {
    use egui::TouchPhase::{End, Start};

    let map = touch_play_map();
    let mut router = Router::new(&map)?;
    let mut capture = synthetic_capture();
    let ctx = egui::Context::default();
    let origin = egui::pos2(340.0, 160.0);
    for (focused, phase) in [(true, Start), (false, End), (true, End)] {
        touch_play_frame(
            &ctx,
            &mut capture,
            &mut router,
            None,
            focused,
            vec![touch(1, phase, origin)],
        );
        assert!(!router.next_tick().players[0].pressed(Action::Ability));
    }

    let mut overlay = Menu::new(zeph_ui::Document::from_json(
        br#"{"schema_version":3,"startup_layer":"overlay",
             "layers":[{"layer":"overlay","policy":{"capture_pointer":true}}],"nodes":[]}"#,
    )?)?;
    touch_play_frame(
        &ctx,
        &mut capture,
        &mut router,
        None,
        true,
        vec![touch(1, Start, origin)],
    );
    touch_play_frame(
        &ctx,
        &mut capture,
        &mut router,
        Some(&mut overlay),
        true,
        vec![
            touch(1, End, origin),
            touch(1, Start, origin),
            touch(1, End, origin),
        ],
    );
    assert!(!router.next_tick().players[0].pressed(Action::Ability));

    let document = zeph_ui::Document::from_json(
        br#"{
            "schema_version": 3,
            "startup_layer": "menu-test",
            "layers": [{"layer": "menu-test", "policy": {
                "capture_gameplay": true, "capture_navigation": true, "capture_pointer": true
            }}],
            "nodes": [
                {"id": 1, "layer": "menu-test", "layout": {"size": [100, 40]},
                 "kind": {"type": "button", "intent": "back"}}
            ]
        }"#,
    )?;
    let mut menu = Menu::new(document)?;
    menu.layout([400.0, 200.0], [0.0; 4])?;
    let rect = menu.ui().items()[0].rect;
    let y = (rect.min[1] + rect.max[1]) * 0.5;
    let button = egui::pos2(rect.max[0] - 2.0, y);
    let beside_button = egui::pos2(rect.max[0] + 2.0, y);
    assert_eq!(menu.ui().hit_test(button.into()), Some(1));
    assert_eq!(menu.ui().hit_test(beside_button.into()), None);
    let mut step = |phase, pos| {
        touch_play_frame(
            &ctx,
            &mut capture,
            &mut router,
            Some(&mut menu),
            true,
            vec![touch(1, phase, pos)],
        );
        router.next_tick().players[0].pressed(Action::Confirm)
    };
    assert!(!step(Start, button));
    assert!(!step(End, beside_button));
    assert!(!step(Start, origin));
    assert!(step(End, origin));

    assert!(!step(Start, origin));
    for (scope, context) in [
        (TouchScope::Gameplay, Context::Gameplay),
        (menu.touch_scope(), Context::Menu),
    ] {
        capture.sync_touch_scope(&mut router, scope);
        router.event(zeph_input::Event::SetContext { context })?;
    }
    touch_play_frame(
        &ctx,
        &mut capture,
        &mut router,
        Some(&mut menu),
        true,
        vec![touch(1, End, origin)],
    );
    assert!(!router.next_tick().players[0].pressed(Action::Confirm));
    Ok(())
}

#[test]
fn modal_touch_drag_pulses_on_lift_and_drops_input_after_the_page_changes() -> Result<()> {
    use egui::TouchPhase::{End, Move, Start};
    use zeph_input::ActionName;
    use zeph_ui::{Document, Layer};

    let mut menu = Menu::new(Document::from_json(
        br#"{
        "schema_version": 3,
        "startup_layer": "title",
        "layers": [{"layer": "title"}, {"layer": "inventory"}],
        "nodes": [
            {"id": 1, "layer": "title", "layout": {"size": [100, 40]},
             "menu_action": "open_inventory",
             "kind": {"type": "button", "intent": {"open_page": {"page": "inventory"}}}},
            {"id": 2, "layer": "title", "layout": {"offset": [0, 50], "size": [100, 40]},
             "disabled": true, "kind": {"type": "button", "intent": "back"}},
            {"id": 3, "layer": "inventory", "layout": {"size": [100, 40]},
             "menu_action": "open_inventory", "kind": {"type": "button", "intent": "back"}}
        ]
    }"#,
    )?)?;
    let name = ActionName::new("open_inventory")?;
    let mut map = ActionMap::default();
    map.named_actions.push(name);
    let binding = map
        .bindings
        .iter_mut()
        .find(|binding| {
            binding.context == Context::Menu
                && binding.control == Control::Touch(TouchControl::Right)
        })
        .unwrap();
    binding.action = Action::Named(name);

    let title = Layer::named("title")?;
    let inventory = Layer::named("inventory")?;
    let mut router = Router::new(&map)?;
    let mut capture = synthetic_capture();
    let ctx = egui::Context::default();
    let origin = egui::pos2(140.0, 20.0);
    let disabled = egui::pos2(50.0, 70.0);
    let button = egui::pos2(50.0, 20.0);
    let right = |point: egui::Pos2| point + egui::vec2(40.0, 0.0);
    let mut sample = |menu: &mut Menu, router: &mut Router, events| {
        touch_play_frame(&ctx, &mut capture, router, Some(menu), true, events);
    };
    sample(
        &mut menu,
        &mut router,
        vec![touch(1, Start, disabled), touch(1, End, right(disabled))],
    );
    assert!(!router.pending().players[0].has_named_press());
    sample(
        &mut menu,
        &mut router,
        vec![touch(1, Start, origin), touch(1, Move, right(origin))],
    );
    assert!(!router.pending().players[0].has_named_press());
    assert_eq!(menu.ui().layer(), title);
    sample(
        &mut menu,
        &mut router,
        vec![touch(1, Move, button), touch(1, End, button)],
    );
    assert!(router.pending().players[0].pressed(Action::Named(name)));
    assert!(router.pending().players[0].released(Action::Named(name)));
    assert!(menu.route_actions(&mut router)?);
    assert_eq!(menu.ui().layer(), inventory);

    sample(
        &mut menu,
        &mut router,
        vec![
            touch(1, Start, origin),
            touch(1, End, right(origin)),
            touch(2, Start, button),
            touch(2, End, button),
        ],
    );
    assert_eq!(menu.ui().layer(), title);
    assert!(!router.pending().players[0].has_named_press());
    Ok(())
}

#[test]
fn gameplay_visibility_applies_between_clicks_in_one_egui_batch() -> Result<()> {
    let project = zeph_render::Project::read_manifest(
        &br#"{
          "version":1,"title":"Menu","default_scene":"first",
          "scenes":[{
            "id":"first","title":"First","background":[0,0,0],
            "geometry":{"type":"entities","entities":[],
                        "gameplay_values":{"visible":true,"score":0}},
            "runtime_ui":{
              "document":"ui/menu","font":"texture/canvas-font",
              "gameplay_visibility":[{"widget":2,"variable":"visible","visible_when":true}],
              "gameplay_actions":{
                "gameplay/hide":{"variable":"visible","action":{"type":"set","value":false}},
                "gameplay/bump":{"variable":"score","action":{"type":"add_integer","amount":1}}
              }
            }
          }],
          "runtime_ui_overrides":{
            "ui/menu":{
              "schema_version":3,"startup_layer":"title","layers":[{"layer":"title"}],
              "nodes":[
                {"id":1,"layer":"title","layout":{"size":[100,40]},
                 "kind":{"type":"button","intent":{"host_action":{"id":"gameplay/hide"}}}},
                {"id":2,"layer":"title","layout":{"offset":[120,0],"size":[100,40]},
                 "kind":{"type":"button","intent":{"host_action":{"id":"gameplay/bump"}}}}
              ]
            }
          }
        }"#[..],
    )?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let dimensions = [400.0, 200.0];
    scene.menu_mut().unwrap().layout(dimensions, [0.0; 4])?;
    assert_eq!(scene.menu().unwrap().ui().hit_test([160.0, 20.0]), Some(2));
    let mut router = Router::new(project.input_map())?;
    let mut capture = synthetic_capture();
    let ctx = egui::Context::default();
    let events = [30.0, 160.0]
        .into_iter()
        .flat_map(|x| {
            [true, false].map(|pressed| egui::Event::PointerButton {
                pos: egui::pos2(x, 20.0),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            })
        })
        .collect();
    let _ = ctx.run_ui(
        egui::RawInput {
            events,
            ..Default::default()
        },
        |ui| {
            let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0));
            let response = ui.interact(rect, egui::Id::new("visibility"), egui::Sense::click());
            response.request_focus();
            assert!(
                capture
                    .sample(
                        &mut router,
                        &response,
                        MenuTarget::Scene(&mut scene),
                        dimensions,
                        false
                    )
                    .unwrap()
                    .0
            );
        },
    );
    assert_eq!(scene.menu().unwrap().ui().hit_test([160.0, 20.0]), None);
    assert_eq!(scene.gameplay_integer("score"), Some(0));
    Ok(())
}

#[test]
fn composition_and_window_focus_loss_clear_both_duel_keyboards() -> Result<()> {
    let id = egui::Id::new("duel-test-view");
    let game_keys = [egui::Key::D, egui::Key::K].map(|key| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });

    for (focused, events) in [
        (
            true,
            vec![
                egui::Event::Ime(egui::ImeEvent::Preedit {
                    text: "k".into(),
                    active_range_chars: None,
                }),
                egui::Event::Ime(egui::ImeEvent::Commit("k".into())),
                game_keys[1].clone(),
            ],
        ),
        (false, Vec::new()),
    ] {
        let mut router = Router::for_local_duel(&ActionMap::default())?;
        let mut capture = synthetic_capture();
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(
            egui::RawInput {
                events: game_keys.to_vec(),
                ..Default::default()
            },
            |ui| {
                let response = ui.interact(ui.max_rect(), id, egui::Sense::click());
                response.request_focus();
                capture
                    .sample(
                        &mut router,
                        &response,
                        MenuTarget::Menu(None),
                        [100.0; 2],
                        false,
                    )
                    .unwrap();
                let pending = router.pending();
                assert!(pending.players[0].held(Action::MoveRight));
                assert!(pending.players[1].pressed(Action::Ability));
            },
        );
        let _ = ctx.run_ui(
            egui::RawInput {
                focused,
                events,
                ..Default::default()
            },
            |ui| {
                assert!(capture.validate(&mut router, ui.ctx(), true));
                let response = ui.interact(ui.max_rect(), id, egui::Sense::click());
                capture
                    .sample(
                        &mut router,
                        &response,
                        MenuTarget::Menu(None),
                        [100.0; 2],
                        false,
                    )
                    .unwrap();
                assert_eq!(router.pending(), InputFrame::default());
            },
        );
    }
    Ok(())
}

#[test]
fn profile_editor_consumes_text_commands_and_keeps_tab_inside_play() -> Result<()> {
    let document = zeph_ui::Document::from_json(include_bytes!(
        "../../../../../../projects/showcase/assets/ui/text-entry.json"
    ))?;
    let mut menu = Menu::new(document)?;
    let dimensions = [960.0, 600.0];
    menu.layout(dimensions, [0.0; 4])?;
    menu.command(MenuCommand::Pause)?;
    menu.command(MenuCommand::Navigate {
        direction: zeph_ui::Direction::Down,
    })?;
    menu.command(MenuCommand::Activate)?;
    menu.command(MenuCommand::Activate)?;
    let mut router = Router::new(&ActionMap::default())?;
    menu.sync_router(&mut router)?;
    let baseline = router.pending();
    let mut capture = synthetic_capture();
    let ctx = egui::Context::default();
    let id = egui::Id::new("profile-test-view");
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    };
    let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
        let response = ui.interact(ui.max_rect(), id, egui::Sense::click());
        response.request_focus();
        capture
            .sample(
                &mut router,
                &response,
                MenuTarget::Menu(Some(&mut menu)),
                dimensions,
                false,
            )
            .unwrap();
    });
    let _ = ctx.run_ui(
        egui::RawInput {
            events: vec![
                key(egui::Key::W, egui::Modifiers::NONE),
                egui::Event::Text("ab".into()),
                key(egui::Key::ArrowLeft, egui::Modifiers::SHIFT),
                egui::Event::Paste("c".into()),
            ],
            ..Default::default()
        },
        |ui| {
            let response = ui.interact(ui.max_rect(), id, egui::Sense::click());
            capture
                .sample(
                    &mut router,
                    &response,
                    MenuTarget::Menu(Some(&mut menu)),
                    dimensions,
                    false,
                )
                .unwrap();
            assert_eq!(menu.ui().text_view(23).unwrap().text, "ac");
            assert_eq!(router.pending(), baseline);
        },
    );
    let _ = ctx.run_ui(
        egui::RawInput {
            events: vec![key(egui::Key::Tab, egui::Modifiers::NONE)],
            ..Default::default()
        },
        |ui| {
            assert!(!capture.validate(&mut router, ui.ctx(), true));
            let response = ui.interact(ui.max_rect(), id, egui::Sense::click());
            capture
                .sample(
                    &mut router,
                    &response,
                    MenuTarget::Menu(Some(&mut menu)),
                    dimensions,
                    false,
                )
                .unwrap();
            let state = menu.snapshot();
            assert_eq!(state.focus, Some(24));
            assert_eq!(state.effective.profile_name, "ac");
            assert!(state.saved.profile_name.is_empty());
        },
    );
    Ok(())
}

#[test]
fn unicode_profile_keeps_play_capture_through_ime_preedit_and_commit() -> Result<()> {
    let document = zeph_ui::Document::from_json(include_bytes!(
        "../../../../../../projects/showcase/assets/ui/unicode-labels.json"
    ))?;
    let mut menu = Menu::new(document)?;
    let dimensions = [960.0, 600.0];
    menu.enable_unicode_entry();
    menu.layout(dimensions, [0.0; 4])?;
    menu.command(MenuCommand::Pause)?;
    menu.command(MenuCommand::Navigate {
        direction: zeph_ui::Direction::Down,
    })?;
    menu.command(MenuCommand::Activate)?;
    menu.command(MenuCommand::Activate)?;
    let mut router = Router::new(&ActionMap::default())?;
    menu.sync_router(&mut router)?;
    let baseline = router.pending();
    let mut capture = synthetic_capture();
    let ctx = egui::Context::default();
    let id = egui::Id::new("unicode-profile-test-view");
    let mut step = |events: Vec<egui::Event>, expected: &str, composition| {
        let output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                assert!(!capture.validate(&mut router, ui.ctx(), true));
                let response = ui.interact(ui.max_rect(), id, egui::Sense::click());
                if !response.has_focus() {
                    response.request_focus();
                }
                capture
                    .sample(
                        &mut router,
                        &response,
                        MenuTarget::Menu(Some(&mut menu)),
                        dimensions,
                        false,
                    )
                    .unwrap();
                let view = menu.ui().text_view(23).unwrap();
                assert_eq!(view.text, expected);
                assert_eq!(view.composition.is_some(), composition);
                assert_eq!(router.pending(), baseline);
            },
        );
        let ime = output.platform_output.ime.unwrap();
        assert_eq!(ime.rect, ime.cursor_rect);
        if composition {
            assert!(!ime.should_interrupt_composition);
        }
        ime.rect
    };
    let initial = step(Vec::new(), "", false);
    let typed = step(vec![egui::Event::Text("Caf".into())], "Caf", false);
    assert!(typed.min.x > initial.min.x);
    assert_eq!(typed.height(), initial.height());
    step(
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "é".into(),
            active_range_chars: Some(0..1),
        })],
        "Café",
        true,
    );
    step(
        vec![egui::Event::Ime(egui::ImeEvent::Commit("é".into()))],
        "Café",
        false,
    );
    assert!(menu.snapshot().saved.profile_name.is_empty());
    Ok(())
}

#[test]
fn play_routes_clipboard_events_to_the_focused_profile_and_records_only_edits() -> Result<()> {
    let document = zeph_ui::Document::from_json(include_bytes!(
        "../../../../../../projects/showcase/assets/ui/unicode-labels.json"
    ))?;
    let dimensions = [960.0, 600.0];
    let mut menu = Menu::new(document)?;
    menu.enable_unicode_entry();
    menu.layout(dimensions, [0.0; 4])?;
    menu.command(MenuCommand::Pause)?;
    menu.command(MenuCommand::Navigate {
        direction: zeph_ui::Direction::Down,
    })?;
    menu.command(MenuCommand::Activate)?;
    menu.command(MenuCommand::Activate)?;
    let mut router = Router::new(&ActionMap::default())?;
    menu.sync_router(&mut router)?;
    let baseline = router.pending();
    let mut capture = synthetic_capture();
    let ctx = egui::Context::default();
    menu.record_input();
    let id = egui::Id::new("clipboard-profile-test-view");
    let select = egui::Event::Key {
        key: egui::Key::ArrowLeft,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::SHIFT,
    };
    for (events, draft, copied) in [
        (
            vec![
                egui::Event::Paste("Café🐱".into()),
                select,
                egui::Event::Copy,
            ],
            "Café🐱",
            Some("🐱"),
        ),
        (vec![egui::Event::Cut], "Café", Some("🐱")),
        (
            vec![egui::Event::Cut, egui::Event::Paste("invalid\nline".into())],
            "Café",
            None,
        ),
        (vec![egui::Event::Paste("Σ".into())], "CaféΣ", None),
    ] {
        let output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                let response = ui.interact(ui.max_rect(), id, egui::Sense::click());
                response.request_focus();
                capture
                    .sample(
                        &mut router,
                        &response,
                        MenuTarget::Menu(Some(&mut menu)),
                        dimensions,
                        false,
                    )
                    .unwrap();
                assert_eq!(menu.ui().text_view(23).unwrap().text, draft);
                assert_eq!(router.pending(), baseline);
            },
        );
        assert_eq!(
            output
                .platform_output
                .commands
                .iter()
                .find_map(|command| match command {
                    egui::OutputCommand::CopyText(text) => Some(text.as_str()),
                    _ => None,
                }),
            copied
        );
    }
    let actions: Vec<_> = menu.drain_recorded_input().collect();
    assert_eq!(actions.len(), 4);
    assert!(matches!(
        actions[2],
        zeph_ui::menu::RecordedInput::Command {
            command: MenuCommand::Text {
                edit: TextEdit::Delete
            },
        }
    ));
    Ok(())
}
