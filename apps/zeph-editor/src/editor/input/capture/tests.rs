use super::*;
use zeph_input::{Action, ActionMap, InputFrame};

fn synthetic_capture() -> Capture {
    Capture {
        use_synthetic_input: true,
        ..Capture::default()
    }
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
                        dimensions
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
                    .sample(&mut router, &response, MenuTarget::Menu(None), [100.0; 2])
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
                    .sample(&mut router, &response, MenuTarget::Menu(None), [100.0; 2])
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
                response.request_focus();
                capture
                    .sample(
                        &mut router,
                        &response,
                        MenuTarget::Menu(Some(&mut menu)),
                        dimensions,
                    )
                    .unwrap();
                let view = menu.ui().text_view(23).unwrap();
                assert_eq!(view.text, expected);
                assert_eq!(view.composition.is_some(), composition);
                assert_eq!(router.pending(), baseline);
            },
        );
        assert!(output.platform_output.ime.is_some());
    };
    step(vec![egui::Event::Text("Caf".into())], "Caf", false);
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
