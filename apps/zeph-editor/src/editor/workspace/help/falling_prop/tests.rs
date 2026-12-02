use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use zeph_render::editing::EditSession;

use super::super::{Editor, EditorApp, Help, Panel, TOPICS, select_authored_entity};
use crate::editor::play;

const SCENE: &str = "workshop";
const WORKFLOW: &str = "Make a 3D prop fall";
const MANIFEST: &[u8] = br#"{
    "version":1,"title":"Falling prop","default_scene":"workshop",
    "scenes":[
        {"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"cube","name":"Cube","visual":{"type":"cube"}},
                {"id":"boxed","name":"Boxed cube","components":[
                    {"type":"zeph/box-collider-3d","version":1}
                ]},
                {"id":"motor","name":"Motor","transform":{"translation":[10,0,0]},"components":[
                    {"type":"zeph/character-motor-3d","version":1}
                ]},
                {"id":"body","name":"Body","components":[
                    {"type":"zeph/rigid-body-3d","version":1},
                    {"type":"zeph/box-collider-3d","version":1}
                ]}
            ]}},
        {"id":"legacy","title":"Legacy","background":[0,0,0],"geometry":{"type":"triangle"}}
    ]
}"#;

struct Replay {
    app: EditorApp,
    context: egui::Context,
    _root: tempfile::TempDir,
}

impl Replay {
    fn new() -> anyhow::Result<Self> {
        Self::from_manifest(MANIFEST)
    }

    fn from_manifest(manifest: &[u8]) -> anyhow::Result<Self> {
        let root = tempfile::tempdir()?;
        let editor = Editor::from_session(EditSession::read_manifest(manifest)?, root.path(), None);
        let mut app = EditorApp::from_editor(editor, root.path(), None);
        app.set_panel_visible(Panel::Inspector, false)?;
        app.set_panel_visible(Panel::Hierarchy, false)?;
        app.set_panel_visible(Panel::Project, false)?;
        let context = egui::Context::default();
        context.all_styles_mut(|style| style.animation_time = 0.0);
        Ok(Self {
            app,
            context,
            _root: root,
        })
    }

    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 900.0))),
                events,
                ..Default::default()
            },
            |ui| {
                if Help::shortcut(ui) {
                    self.app.help.open(ui.ctx());
                }
                if self.app.help.is_open() {
                    self.app.show_help(ui.ctx());
                } else {
                    self.app.editor.inspector_header(ui);
                    self.app.editor.inspector(ui);
                }
            },
        )
    }

    fn press(&mut self, key: Key) -> egui::FullOutput {
        self.frame(
            [true, false]
                .into_iter()
                .map(|pressed| Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                })
                .collect(),
        )
    }

    fn search(&mut self, query: &str) -> egui::FullOutput {
        self.press(Key::F1);
        self.frame(vec![]);
        let output = self.frame(vec![Event::Text(query.to_owned())]);
        assert!(has_label(&output, WORKFLOW));
        output
    }

    fn activate(&mut self) -> egui::FullOutput {
        self.press(Key::Enter);
        assert!(!self.app.help.is_open());
        self.frame(vec![]);
        self.frame(vec![])
    }

    fn click(&mut self, label: &str) {
        let pos = label_position(&self.frame(vec![]), label)
            .unwrap_or_else(|| panic!("Missing control: {label}"));
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
            pressed,
        };
        self.frame(vec![Event::PointerMoved(pos), button(true)]);
        self.frame(vec![button(false)]);
    }
}

fn has_label(output: &egui::FullOutput, label: &str) -> bool {
    label_position(output, label).is_some()
}

fn label_position(output: &egui::FullOutput, label: &str) -> Option<Pos2> {
    fn find(shape: &egui::Shape, label: &str) -> Option<Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|entry| find(&entry.shape, label))
}

#[test]
fn falling_prop_help_opens_the_real_picker_and_reveals_staged_and_active_bodies()
-> anyhow::Result<()> {
    for query in ["float", "gravity", "crate", "physics", "rigid body"] {
        let first = TOPICS.iter().find(|topic| topic.matches(query)).unwrap();
        assert_eq!(first.title, WORKFLOW);
    }

    let mut replay = Replay::new()?;
    let revision = replay.app.editor.session.revision();
    let original = replay.app.editor.session.manifest_json()?;
    assert!(has_label(
        &replay.search("crate floats"),
        "Open Add Component"
    ));
    let enter = |pressed, repeat| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    };
    replay.frame(vec![enter(true, false)]);
    assert!(!replay.app.help.is_open());
    replay.frame(vec![]);
    let picker = replay.frame(vec![enter(true, true)]);
    replay.frame(vec![enter(false, false)]);
    assert!(replay.app.layout.panel_active(Panel::Inspector));
    assert!(has_label(&picker, "Rigid Body 3D"));
    assert!(!has_label(&picker, "Box Collider 3D"));
    assert_eq!(replay.app.editor.session.manifest_json()?, original);
    assert_eq!(replay.app.editor.session.undo_history().len(), 0);

    replay.press(Key::Enter);
    let staged = replay.app.editor.session.manifest_json()?;
    assert_ne!(staged, original);
    assert_eq!(replay.app.editor.session.revision(), revision + 1);
    assert!(has_label(&replay.search("gravity"), "Open Rigid Body 3D"));
    let inspector = replay.activate();
    assert!(has_label(&inspector, "Add Box Collider 3D"));
    assert!(has_label(&inspector, "Gravity Scale"));
    assert!(!has_label(&inspector, "Transform"));
    assert_eq!(replay.app.editor.session.manifest_json()?, staged);
    assert_eq!(replay.app.editor.session.undo_history().len(), 1);

    select_authored_entity(&mut replay.app.editor, Some("boxed"), false)?;
    assert!(has_label(&replay.search("float"), "Open Add Component"));
    assert!(has_label(&replay.activate(), "Rigid Body 3D"));
    replay.press(Key::Escape);

    select_authored_entity(&mut replay.app.editor, Some("body"), false)?;
    assert!(has_label(&replay.search("physics"), "Open Rigid Body 3D"));
    let inspector = replay.activate();
    assert!(has_label(&inspector, "Gravity Scale"));
    assert!(!has_label(&inspector, "Add Box Collider 3D"));
    assert_eq!(replay.app.editor.session.manifest_json()?, staged);
    assert_eq!(replay.app.editor.session.undo_history().len(), 1);
    Ok(())
}

#[test]
fn falling_prop_help_routes_missing_and_incompatible_selections_and_blocks_play()
-> anyhow::Result<()> {
    let mut replay = Replay::new()?;
    let original = replay.app.editor.session.manifest_json()?;

    select_authored_entity(&mut replay.app.editor, None, false)?;
    let help = replay.search("crate");
    assert!(has_label(
        &help,
        "Select one prop in the Hierarchy, or add a Cube with Add root."
    ));
    assert!(has_label(&help, "Open Hierarchy"));
    replay.activate();
    assert!(replay.app.layout.panel_active(Panel::Hierarchy));
    assert_eq!(replay.app.editor.entities.selected(), None);

    select_authored_entity(&mut replay.app.editor, Some("motor"), false)?;
    let help = replay.search("crate");
    assert!(has_label(
        &help,
        "Rigid Body 3D and Character Motor 3D need separate entities."
    ));
    assert!(has_label(&help, "Open Hierarchy"));
    replay.activate();
    assert_eq!(replay.app.editor.entities.selected(), Some("motor"));

    replay.app.editor.activate_scene_tab("legacy".to_owned())?;
    let help = replay.search("crate");
    assert!(has_label(
        &help,
        "Open a 3D entity scene, such as a scene from Blank 3D."
    ));
    assert!(has_label(&help, "Open Scenes"));
    replay.activate();
    assert!(replay.app.layout.panel_active(Panel::Project));

    replay.app.editor.activate_scene_tab(SCENE.to_owned())?;
    select_authored_entity(&mut replay.app.editor, Some("body"), false)?;
    replay.app.editor.change_play(play::Command::Start)?;
    let help = replay.search("crate");
    assert!(has_label(&help, "Stop Play to edit Rigid Body 3D."));
    replay.press(Key::Enter);
    assert!(replay.app.help.is_open());
    replay.app.editor.change_play(play::Command::Pause)?;
    let help = replay.press(Key::Enter);
    assert!(has_label(&help, "Stop Play to edit Rigid Body 3D."));
    assert!(replay.app.help.is_open());
    replay.app.editor.change_play(play::Command::Stop)?;
    assert!(has_label(&replay.frame(vec![]), "Open Rigid Body 3D"));
    assert!(has_label(&replay.activate(), "Gravity Scale"));
    assert_eq!(replay.app.editor.session.manifest_json()?, original);
    assert_eq!(replay.app.editor.session.undo_history().len(), 0);
    Ok(())
}

#[test]
fn falling_prop_help_and_picker_agree_on_motion_ownership_without_blocking_staging()
-> anyhow::Result<()> {
    let mut replay = Replay::from_manifest(
        br#"{
            "version":1,"title":"Motion owners","default_scene":"workshop",
            "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
                "geometry":{"type":"entities","entities":[
                    {"id":"script","name":"Scripted","components":[
                        {"type":"zeph/luau-script","version":1,"fields":{"source":"script/motion"}}
                    ]},
                    {"id":"moving","name":"Moving","components":[
                        {"type":"zeph/behavior-state-machine","version":1,"fields":{
                            "initial":"Patrol","states":[{"name":"Patrol",
                            "motion":{"type":"move_to","offset":[1,0,0],"speed":1}}]
                        }}
                    ]},
                    {"id":"staged","name":"Staged","parent":"moving"},
                    {"id":"fixed","name":"Fixed","components":[
                        {"type":"zeph/behavior-state-machine","version":1,"fields":{
                            "initial":"Idle","states":[{"name":"Idle"}]
                        }}
                    ]}
                ]}}]
        }"#,
    )?;
    let revision = replay.app.editor.session.revision();
    for (id, reason) in [
        (
            "script",
            "Use a separate entity from the enabled script for 3D physics.",
        ),
        (
            "moving",
            "Use a separate entity from the Gameplay State Machine that moves this entity.",
        ),
    ] {
        select_authored_entity(&mut replay.app.editor, Some(id), false)?;
        let help = replay.search("crate");
        assert!(has_label(&help, reason));
        assert!(has_label(&help, "Open Hierarchy"));
        replay.activate();

        replay.click("Add Component");
        let picker = replay.frame(vec![Event::Text("rigid body 3d".to_owned())]);
        assert!(has_label(&picker, "Rigid Body 3D"));
        replay.press(Key::Enter);
        assert!(replay.app.editor.error.is_none());
        assert_eq!(replay.app.editor.session.revision(), revision);
        replay.press(Key::Escape);
    }

    const ANCESTOR: &str = "3D physics needs fixed ancestors. Move this prop to a separate root.";
    select_authored_entity(&mut replay.app.editor, Some("staged"), false)?;
    let help = replay.search("crate");
    assert!(has_label(&help, ANCESTOR));
    assert!(has_label(&help, "Open Hierarchy"));
    replay.activate();

    replay.click("Add Component");
    replay.frame(vec![Event::Text("rigid body 3d".to_owned())]);
    replay.press(Key::Enter);
    assert_eq!(replay.app.editor.session.revision(), revision + 1);
    let help = replay.search("crate");
    assert!(has_label(&help, ANCESTOR));
    assert!(has_label(&help, "Open Rigid Body 3D"));
    let inspector = replay.activate();
    assert!(has_label(&inspector, ANCESTOR));
    replay.click("Add Box Collider 3D");
    assert_eq!(replay.app.editor.session.revision(), revision + 1);
    assert!(replay.app.editor.error.is_none());

    select_authored_entity(&mut replay.app.editor, Some("fixed"), false)?;
    assert!(has_label(&replay.search("crate"), "Open Add Component"));
    assert!(has_label(&replay.activate(), "Rigid Body 3D"));
    replay.press(Key::Enter);
    assert_eq!(replay.app.editor.session.revision(), revision + 2);
    Ok(())
}

#[test]
fn falling_prop_help_refuses_activation_with_incompatible_descendants() -> anyhow::Result<()> {
    let mut replay = Replay::from_manifest(
        br#"{
            "version":1,"title":"Descendants","default_scene":"workshop",
            "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
                "geometry":{"type":"entities","entities":[
                    {"id":"staged","name":"Staged","components":[
                        {"type":"zeph/rigid-body-3d","version":1}
                    ]},
                    {"id":"group","name":"Group","parent":"staged"},
                    {"id":"collider","name":"Collider","parent":"group","components":[
                        {"type":"zeph/box-collider-3d","version":1}
                    ]},
                    {"id":"boxed","name":"Boxed","components":[
                        {"type":"zeph/box-collider-3d","version":1}
                    ]},
                    {"id":"motor","name":"Motor","parent":"boxed","components":[
                        {"type":"zeph/character-motor-3d","version":1}
                    ]},
                    {"id":"valid","name":"Valid","components":[
                        {"type":"zeph/box-collider-3d","version":1}
                    ]},
                    {"id":"art","name":"Art","parent":"valid","visual":{"type":"cube"}}
                ]}}]
        }"#,
    )?;
    let revision = replay.app.editor.session.revision();
    const COLLIDER: &str = "Move the child collider or controller outside this prop's branch.";
    select_authored_entity(&mut replay.app.editor, Some("staged"), false)?;
    let help = replay.search("crate");
    assert!(has_label(&help, COLLIDER));
    assert!(has_label(&help, "Open Rigid Body 3D"));
    assert!(has_label(&replay.activate(), COLLIDER));
    replay.click("Add Box Collider 3D");
    assert!(replay.app.editor.error.is_none());
    assert_eq!(replay.app.editor.session.revision(), revision);

    select_authored_entity(&mut replay.app.editor, Some("boxed"), false)?;
    let help = replay.search("crate");
    assert!(has_label(&help, COLLIDER));
    assert!(has_label(&help, "Open Hierarchy"));
    replay.activate();

    select_authored_entity(&mut replay.app.editor, Some("valid"), false)?;
    assert!(has_label(&replay.search("crate"), "Open Add Component"));
    assert!(has_label(&replay.activate(), "Rigid Body 3D"));
    replay.press(Key::Enter);
    assert_eq!(replay.app.editor.session.revision(), revision + 1);
    Ok(())
}
