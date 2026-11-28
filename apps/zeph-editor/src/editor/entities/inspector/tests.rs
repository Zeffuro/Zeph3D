use std::path::Path;

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};
use zeph_render::components::{PROJECTED_DECAL_ID, VISUAL_OFFSET_ID};
use zeph_render::editing::{EditCommand, EditSession};

use crate::editor::{Editor, scene_entities};

const SCENE: &str = "workshop";
const MANIFEST: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"workshop",
    "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
        "geometry":{"type":"entities","entities":[
            {"id":"cube","name":"Cube","visual":{"type":"cube"}},
            {"id":"peer","name":"Peer","components":[{"type":"zeph/projected-decal","version":99}]}
        ]}}]
}"#;

struct Replay {
    editor: Editor,
    context: egui::Context,
    width: f32,
}

impl Replay {
    fn new() -> anyhow::Result<Self> {
        zeph_showcase_game::register()?;
        Ok(Self {
            editor: Editor::from_session(
                EditSession::read_manifest(MANIFEST)?,
                Path::new("."),
                None,
            ),
            context: egui::Context::default(),
            width: 400.0,
        })
    }

    fn draw(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 1300.0))),
                events,
                ..Default::default()
            },
            |ui| {
                self.editor.inspector_header(ui);
                self.editor.inspector(ui);
            },
        )
    }

    fn click(&mut self, label: &str) {
        let pos = position(&self.draw(vec![]), label).expect(label);
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.draw(vec![Event::PointerMoved(pos), button(true), button(false)]);
    }

    fn press(&mut self, key: Key) {
        self.draw(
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
        );
    }
}

fn position(output: &egui::FullOutput, label: &str) -> Option<Pos2> {
    fn find(shape: &Shape, label: &str) -> Option<Pos2> {
        match shape {
            Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect().center())
            }
            Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, label)),
            _ => None,
        }
    }
    output
        .shapes
        .iter()
        .find_map(|shape| find(&shape.shape, label))
}

#[test]
fn transform_axes_share_a_row_and_stack_when_the_inspector_is_narrow() -> anyhow::Result<()> {
    let mut replay = Replay::new()?;
    let axes =
        |output: &egui::FullOutput| ["X", "Y", "Z"].map(|axis| position(output, axis).unwrap());
    let [x, y, z] = axes(&replay.draw(vec![]));
    assert!(x.x < y.x && y.x < z.x);
    assert!((x.y - y.y).abs() < 2.0 && (y.y - z.y).abs() < 2.0);
    replay.width = 185.0;
    let [x, y, z] = axes(&replay.draw(vec![]));
    assert!((x.x - y.x).abs() < 2.0 && (y.x - z.x).abs() < 2.0);
    assert!(x.y < y.y && y.y < z.y);
    Ok(())
}

#[test]
fn property_search_reveals_collapsed_fields_and_restores_the_expansion_state() -> anyhow::Result<()>
{
    let mut replay = Replay::new()?;
    let selected = replay.editor.entities.selected().map(str::to_owned);
    let revision = replay.editor.session.revision();
    replay.click("Transform");
    for _ in 0..20 {
        replay.draw(vec![]);
    }
    assert!(position(&replay.draw(vec![]), "Rotation (degrees)").is_none());
    replay.click("Search properties");
    let results = replay.draw(vec![Event::Text("TRANSFORM degrees".to_owned())]);
    assert!(position(&results, "Rotation (degrees)").is_some());
    assert!(position(&results, "Translation").is_none());
    assert!(position(&results, "Asset").is_none());
    assert_eq!(replay.editor.entities.selected(), selected.as_deref());
    assert_eq!(replay.editor.session.revision(), revision);

    replay.draw(vec![Event::Key {
        key: Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        },
    }]);
    replay.press(Key::Backspace);
    let cleared = replay.draw(vec![]);
    assert!(position(&cleared, "Search properties").is_some());
    assert!(position(&cleared, "Rotation (degrees)").is_none());
    assert!(position(&cleared, "Asset").is_some());
    Ok(())
}

#[test]
fn identity_properties_use_rows_in_wide_docks_and_stack_in_narrow_docks() -> anyhow::Result<()> {
    let mut replay = Replay::new()?;
    let wide = replay.draw(vec![]);
    let parent = position(&wide, "Parent").unwrap();
    let root = position(&wide, "Root").unwrap();
    assert!(root.x > parent.x);
    assert!((root.y - parent.y).abs() < 4.0);
    replay.width = 185.0;
    let narrow = replay.draw(vec![]);
    assert!(position(&narrow, "Root").unwrap().y > position(&narrow, "Parent").unwrap().y);
    Ok(())
}

#[test]
fn component_picker_is_explicit_and_preserves_attachment_rules() -> anyhow::Result<()> {
    let mut replay = Replay::new()?;
    let original = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    assert!(position(&replay.draw(vec![]), "Search components").is_none());
    replay.click("Add Component");
    assert!(position(&replay.draw(vec![]), "Visual Offset").is_some());
    let empty = replay.draw(vec![Event::Text("missing-component".to_owned())]);
    assert!(position(&empty, "No matching components").is_some());
    replay.press(Key::Escape);
    assert!(position(&replay.draw(vec![]), "Search components").is_none());
    assert_eq!(replay.editor.session.manifest_json()?, original);

    replay.width = 185.0;
    replay.click("Add Component");
    let categories = replay.draw(vec![]);
    assert!(position(&categories, "Effects").is_some());
    assert!(position(&categories, "Rendering").is_some());
    let filtered = replay.draw(vec![Event::Text("effects particle".to_owned())]);
    assert!(position(&filtered, "Particle Emitter").is_some());
    assert!(position(&filtered, "Rendering").is_none());
    replay.press(Key::Escape);
    replay.width = 400.0;

    replay.click("Add Component");
    replay.draw(vec![]);
    let filtered = replay.draw(vec![Event::Text("ZePh/ViSuAl-OfFsEt".to_owned())]);
    assert!(position(&filtered, "Visual Offset").is_some());
    assert!(position(&filtered, "Shared Visual").is_none());
    replay.press(Key::Enter);
    let scene = scene_entities(&replay.editor.session, SCENE).unwrap();
    assert!(scene.entities[0].components.get(VISUAL_OFFSET_ID).is_some());
    assert_eq!(replay.editor.session.revision(), revision + 1);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, original);

    replay.click("Add Component");
    replay.draw(vec![]);
    let filtered = replay.draw(vec![Event::Text("particle".to_owned())]);
    assert!(position(&filtered, "Visual Offset").is_none());
    replay.click("Particle Emitter");
    assert!(replay.editor.selected_particle_emitter().is_some());
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, original);

    let scene = scene_entities(&replay.editor.session, SCENE)
        .unwrap()
        .clone();
    assert!(
        replay
            .editor
            .entities
            .select_entity(SCENE, &scene, Some("peer"), true)
    );
    replay.click("Add Component");
    let multiple = replay.draw(vec![]);
    assert!(position(&multiple, "Projected Decal").is_none());
    assert!(position(&multiple, "Particle Emitter").is_none());
    replay.draw(vec![Event::Text("offset".to_owned())]);
    replay.click("Visual Offset");
    let scene = scene_entities(&replay.editor.session, SCENE).unwrap();
    assert!(
        scene
            .entities
            .iter()
            .all(|entity| entity.components.get(VISUAL_OFFSET_ID).is_some())
    );
    assert_eq!(
        scene.entities[1]
            .components
            .get(PROJECTED_DECAL_ID)
            .unwrap()
            .version(),
        99
    );
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, original);
    Ok(())
}

#[test]
fn game_owned_component_uses_generic_inspector_controls() -> anyhow::Result<()> {
    let mut replay = Replay::new()?;
    replay.click("Add Component");
    replay.click("Patrol");
    let output = replay.draw(vec![]);
    assert!(position(&output, "Travel Speed").is_some());
    assert!(position(&output, "Patrol Range").is_some());
    replay.click("Enabled");
    let records = &scene_entities(&replay.editor.session, SCENE)
        .unwrap()
        .entities[0]
        .components;
    let record = records.get("showcase/patrol").unwrap();
    assert_eq!(record.version(), 2);
    assert_eq!(record.fields()["enabled"], false);
    Ok(())
}
