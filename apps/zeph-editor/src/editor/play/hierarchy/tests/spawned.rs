use super::*;

fn hierarchy_text(
    context: &egui::Context,
    editor: &mut Editor,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Pos2)> {
    context
        .run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 360.0),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.play_hierarchy(ui),
        )
        .shapes
        .into_iter()
        .filter_map(|clipped| match clipped.shape {
            egui::Shape::Text(text) => Some((
                text.galley.text().to_owned(),
                text.visual_bounding_rect().center(),
            )),
            _ => None,
        })
        .collect()
}

fn click_row(context: &egui::Context, editor: &mut Editor, name: &str) {
    let rows = hierarchy_text(context, editor, vec![]);
    let pointer = rows
        .iter()
        .find(|row| row.0 == name)
        .unwrap_or_else(|| panic!("missing {name}: {rows:?}"))
        .1;
    for pressed in [true, false] {
        hierarchy_text(
            context,
            editor,
            vec![
                egui::Event::PointerMoved(pointer),
                egui::Event::PointerButton {
                    pos: pointer,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}

fn key(context: &egui::Context, editor: &mut Editor, key: egui::Key) {
    for pressed in [true, false] {
        hierarchy_text(
            context,
            editor,
            vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
}

#[test]
fn play_hierarchy_keeps_spawned_selection_scoped_to_its_live_instance() -> Result<()> {
    let folder = tempfile::tempdir()?;
    fs::create_dir_all(folder.path().join("assets/script"))?;
    fs::write(
        folder.path().join("assets/script/spawn.luau"),
        r#"--!strict
--@property {"name":"pickup","type":"prefab","default":null}
local first
return function(tick)
    if tick == 1 then
        first = assert(world.spawn(script.pickup, {x=0,y=0,z=0}))
    elseif tick == 3 or tick == 8 then
        assert(world.spawn(script.pickup, {x=1,y=0,z=0}))
    elseif tick == 6 then
        assert(world.despawn(first))
    end
    return {}
end
"#,
    )?;
    let scene = |id: &str, title: &str| {
        json!({
            "id": id, "title":title, "background":[0,0,0], "geometry": {
                "type":"entities", "entities":[{"id":"spawner", "name":"Spawner", "components":[{
                    "type":"zeph/luau-script", "version":1, "fields":{
                        "source":"script/spawn", "script_property/script/spawn/pickup":{"type":"prefab","value":"pickup"}
                    }
                }]}, {"id":"authored", "name":"Authored"}]
            }
        })
    };
    let manifest = json!({
        "version":1, "title":"Live instances", "default_scene":"room",
        "prefabs":{"pickup":{"version":1,"entities":[
            {"id":"frame","name":"Frame","visual":{"type":"cube"}},
            {"id":"token","name":"Token","parent":"frame","visual":{"type":"cube"}}
        ]}},
        "scenes":[scene("room", "Room"), scene("other", "Other")]
    });
    fs::write(folder.path().join("project.json"), manifest.to_string())?;
    let document = EditSession::load(folder.path())?;
    let mut editor = Editor::from_session(document, folder.path(), None);
    editor.select_console_entity(LogLocation {
        scene: "room".into(),
        entity: "authored".into(),
    })?;
    editor.change_play(Command::Start)?;
    editor.change_play(Command::Pause)?;
    let context = egui::Context::default();
    editor.change_play(Command::Advance { ticks: 4 })?;
    click_row(&context, &mut editor, "pickup #1");
    key(&context, &mut editor, egui::Key::ArrowRight);
    key(&context, &mut editor, egui::Key::ArrowRight);
    let selection = |editor: &Editor| {
        let row = editor.play.session.as_ref()?.spawned_hierarchy.selected()?;
        Some((row.entity, row.instance, row.name.clone()))
    };
    let first = selection(&editor).unwrap();
    assert_eq!((first.1, first.2.as_str()), (1, "Token"));
    assert!(
        inspector_text(&egui::Context::default(), &mut editor)
            .iter()
            .any(|text| text == "Spawned prefab · Instance #1")
    );
    assert!(editor.inspected_hierarchy().selected().is_none());

    editor.change_play(Command::Advance { ticks: 3 })?;
    let header = inspector_text(&egui::Context::default(), &mut editor);
    assert!(header.iter().any(|text| text == "Room"));
    assert!(selection(&editor).is_none());
    editor.change_play(Command::Advance { ticks: 2 })?;
    click_row(&context, &mut editor, "pickup #2");
    let retained = selection(&editor).unwrap();
    assert_eq!(retained.1, 2);
    click_row(&context, &mut editor, "pickup #3");
    let replacement = selection(&editor).unwrap();
    assert_eq!(replacement.1, 3);
    assert_ne!(replacement.0, first.0);
    assert_ne!(replacement.0, retained.0);

    editor.install_play_session(Session::new(editor.session.project(), 0, None)?);
    assert!(selection(&editor).is_none());
    editor.change_play(Command::Pause)?;
    editor.change_play(Command::Advance { ticks: 9 })?;
    click_row(&context, &mut editor, "pickup #3");
    assert_eq!(selection(&editor).unwrap().1, 3);
    assert_ne!(selection(&editor).unwrap().0, replacement.0);
    editor.install_play_session(Session::new(editor.session.project(), 1, None)?);
    assert!(selection(&editor).is_none());
    editor.change_play(Command::Stop)?;
    assert_eq!(editor.entities.selected(), Some("authored"));
    assert!(!editor.session.is_dirty());
    Ok(())
}
