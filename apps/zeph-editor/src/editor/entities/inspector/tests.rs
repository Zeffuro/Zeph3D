use std::path::Path;

mod numeric_focus;

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2};
use zeph_render::components::{
    CIRCLE_COLLIDER_2D_ID, ColliderShape2d, PROJECTED_DECAL_ID, VISUAL_OFFSET_ID,
};
use zeph_render::editing::{EditCommand, EditSession};
use zeph_render::{
    BehaviorCondition, BehaviorMotion, BehaviorStateMachine, CharacterTriggerPhase, GameplayValue,
};

use crate::editor::{Editor, scene_entities};

mod pointer_area;
mod trigger_event_labels;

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
        Self::from_manifest(MANIFEST)
    }

    fn from_manifest(manifest: &[u8]) -> anyhow::Result<Self> {
        zeph_showcase_game::register()?;
        Ok(Self {
            editor: Editor::from_session(
                EditSession::read_manifest(manifest)?,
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
fn projected_decal_picker_assigns_a_standalone_srgb_texture_and_undoes() -> anyhow::Result<()> {
    use std::{
        fs,
        time::{Duration, Instant},
    };
    use zeph_asset::{Asset, AssetId, encode};

    const STENCIL: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../projects/showcase/assets/texture/landing-stencil.zasset"
    ));
    const LINEAR: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../projects/showcase/assets/texture/swatch-normal.zasset"
    ));
    let root = tempfile::tempdir()?;
    let textures = root.path().join("assets/texture");
    fs::create_dir_all(textures.join("gltf"))?;
    fs::write(textures.join("landing-stencil.zasset"), STENCIL)?;
    fs::write(textures.join("swatch-normal.zasset"), LINEAR)?;
    let shared = AssetId::parse(format!("texture/gltf/{}", "a".repeat(64)))?;
    let stencil = Asset::decode(STENCIL)?;
    fs::write(
        root.path().join("assets").join(shared.relative_path()),
        encode(
            &shared,
            stencil.kind,
            stencil.schema_version,
            &[],
            stencil.payload,
        )?,
    )?;
    fs::write(
        root.path().join("project.json"),
        br#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{"id":"projector","name":"Projector",
                "components":[{"type":"zeph/projected-decal","version":1}]}]}}]
    }"#,
    )?;

    let (document, session) = crate::editor::Document::load(root.path())?;
    let original = session.manifest_json()?;
    let mut editor = Editor::from_session(session, root.path(), None);
    editor.document = Some(document);
    let deadline = Instant::now() + Duration::from_secs(30);
    while editor.assets.textures().is_empty() {
        if editor.assets.is_busy() {
            editor.assets.poll();
        } else {
            let _ = editor.assets.refresh();
        }
        assert!(Instant::now() < deadline, "asset scan did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    let expected = AssetId::parse("texture/landing-stencil")?;
    assert_eq!(editor.assets.textures().len(), 3);
    assert_eq!(
        editor.assets.decal_textures().as_ref(),
        std::slice::from_ref(&expected)
    );

    let mut replay = Replay {
        editor,
        context: egui::Context::default(),
        width: 400.0,
    };
    replay.click("Search properties");
    replay.draw(vec![Event::Text("Projected Decal".to_owned())]);
    replay.click("Unset");
    let choices = replay.draw(vec![]);
    assert!(position(&choices, expected.as_str()).is_some());
    assert!(position(&choices, "texture/swatch-normal").is_none());
    assert!(position(&choices, shared.as_str()).is_none());
    replay.click("Search Texture");
    replay.draw(vec![Event::Text("landing".to_owned())]);
    replay.click(expected.as_str());

    let scene = scene_entities(&replay.editor.session, SCENE).unwrap();
    let component = scene.entities[0]
        .components
        .get(PROJECTED_DECAL_ID)
        .unwrap();
    assert_eq!(component.fields()["texture"], expected.as_str());
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, original);
    Ok(())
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
fn property_prefab_revert_is_keyboard_accessible_and_scoped_to_overridden_members()
-> anyhow::Result<()> {
    let mut replay = Replay::from_manifest(
        br#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "prefabs":{"stand":{"version":1,"entities":[
            {"id":"cube","name":"Cube","visual":{"type":"cube"},
             "transform":{"translation":[1,2,3]}}
        ]}},
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"left","name":"Instance"},
                {"id":"peer","name":"Peer","transform":{"translation":[9,3,2]}}
            ],"prefab_instances":[{"anchor":"left","prefab":"stand","overrides":{
                "cube":{"transform":{"translation":[7,null,null]}}
            }}]}}]
    }"#,
    )?;
    let scene = scene_entities(&replay.editor.session, SCENE)
        .unwrap()
        .clone();
    let member = scene
        .entities
        .iter()
        .find(|entity| scene.prefab_member(&entity.id).is_some())
        .unwrap();
    for (id, additive) in [("peer", false), (member.id.as_str(), true)] {
        assert!(
            replay
                .editor
                .entities
                .select_entity(SCENE, &scene, Some(id), additive)
        );
    }
    replay.width = 205.0;
    replay.context.enable_accesskit();
    let original = replay.editor.session.manifest_json()?;
    let frame = replay.draw(vec![]);
    assert!(position(&frame, "Mixed origins").is_some());
    let tree = frame.platform_output.accesskit_update.unwrap();
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.label() == Some("Reset Translation X")
            && node.description() == Some("Reset Translation X to 0")
    }));
    let (action, node) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Revert Translation X"))
        .expect("named action for the X override");
    assert_eq!(
        node.description(),
        Some("Restore inherited Translation X on overridden entities")
    );
    for _ in 0..50 {
        if replay
            .context
            .memory(|memory| memory.focused())
            .is_some_and(|id| id.accesskit_id() == *action)
        {
            break;
        }
        replay.press(Key::Tab);
    }
    assert_eq!(
        replay
            .context
            .memory(|memory| memory.focused())
            .map(|id| id.accesskit_id()),
        Some(*action)
    );
    replay.press(Key::Enter);
    let resolved = scene_entities(&replay.editor.session, SCENE).unwrap();
    let lookup = |id| {
        resolved
            .entities
            .iter()
            .find(|entity| entity.id == id)
            .unwrap()
    };
    assert_eq!(lookup("peer").transform.translation, [9.0, 3.0, 2.0]);
    assert_eq!(
        lookup(member.id.as_str()).transform.translation,
        [1.0, 2.0, 3.0]
    );
    assert!(resolved.prefab_instances[0].overrides.is_empty());
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, original);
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
fn property_search_reveals_gameplay_camera_controls() -> anyhow::Result<()> {
    let manifest = br#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","projection":"perspective","background":[0,0,0],
            "geometry":{"type":"entities","entities":[{"id":"actor","name":"Player"}],
                "character":{"actor":"actor","colliders":[]}}}]
    }"#;
    for (query, label) in [
        ("camera pivot", "Camera pivot"),
        ("eye height offset", "Target height offset"),
        ("target height offset", "Target height offset"),
        ("pivot right offset", "Pivot right offset"),
        ("pivot forward offset", "Pivot forward offset"),
        ("look sensitivity", "Look sensitivity"),
        ("capture pointer", "Capture pointer"),
        ("minimum pitch", "Minimum pitch (rad)"),
        ("shoulder offset", "Shoulder offset"),
        ("follow damping", "Follow damping"),
    ] {
        let mut replay = Replay::from_manifest(manifest)?;
        assert!(position(&replay.draw(vec![]), label).is_none(), "{label}");
        assert_eq!(replay.editor.entities.selected(), Some("actor"));
        let revision = replay.editor.session.revision();
        replay.click("Search properties");
        let results = replay.draw(vec![Event::Text(query.to_owned())]);
        assert!(position(&results, label).is_some(), "{query}: {label}");
        assert_eq!(replay.editor.session.revision(), revision);
    }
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
    let rows = replay.draw(vec![]);
    assert!(position(&rows, "2D").is_none());
    let list = position(&rows, "Effects").unwrap();
    replay.draw(vec![
        Event::PointerMoved(list),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -180.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        },
    ]);
    assert!((0..20).any(|_| position(&replay.draw(vec![]), "Visual Offset").is_some()));
    let empty = replay.draw(vec![Event::Text("missing-component".to_owned())]);
    assert!(position(&empty, "No matching components").is_some());
    replay.press(Key::Escape);
    assert!(position(&replay.draw(vec![]), "Search components").is_none());
    assert_eq!(replay.editor.session.manifest_json()?, original);

    replay.width = 185.0;
    replay.click("Add Component");
    let categories = replay.draw(vec![]);
    let list = position(&categories, "Effects").unwrap();
    replay.draw(vec![
        Event::PointerMoved(list),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -180.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        },
    ]);
    assert!((0..20).any(|_| position(&replay.draw(vec![]), "Rendering").is_some()));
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
    let filtered = replay.draw(vec![Event::Text("showcase/countdown".to_owned())]);
    assert!(position(&filtered, "Countdown").is_some());
    assert!(position(&filtered, "Patrol").is_none());
    replay.press(Key::Enter);
    let scene = scene_entities(&replay.editor.session, SCENE).unwrap();
    assert!(
        scene.entities[0]
            .components
            .get("showcase/countdown")
            .is_some()
    );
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

    replay.click("Add Component");
    let filtered = replay.draw(vec![Event::Text(
        "gameplay character controller".to_owned(),
    )]);
    assert!(position(&filtered, "Character Controller").is_some());
    replay.click("Character Controller");
    let scene = scene_entities(&replay.editor.session, SCENE).unwrap();
    assert_eq!(scene.character.as_ref().unwrap().actor, "cube");
    replay.click("Add Component");
    let filtered = replay.draw(vec![Event::Text("character controller".to_owned())]);
    assert!(position(&filtered, "No matching components").is_some());
    replay.press(Key::Escape);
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
fn physics_2d_components_use_the_picker_and_linked_prefab_history() -> anyhow::Result<()> {
    let mut replay = Replay::from_manifest(
        br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "prefabs":{"piece":{"version":1,"entities":[
                {"id":"part","name":"Part","components":[{"type":"zeph/box-collider-2d","version":1}]}
            ]}},
            "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
                "projection":"orthographic",
                "geometry":{"type":"entities","entities":[{"id":"kit","name":"Kit"}],
                    "prefab_instances":[{"anchor":"kit","prefab":"piece"}]}}]
        }"#,
    )?;
    let scene = scene_entities(&replay.editor.session, SCENE)
        .unwrap()
        .clone();
    let part = &scene.entities[1].id;
    assert!(
        replay
            .editor
            .entities
            .select_entity(SCENE, &scene, Some(part), false)
    );
    let revision = replay.editor.session.revision();
    for (query, label) in [
        ("top-down movement", "Top-Down Movement"),
        ("character body", "Character Body 2D"),
    ] {
        replay.click("Add Component");
        let result = replay.draw(vec![Event::Text(query.to_owned())]);
        assert!(position(&result, "2D").is_some());
        assert!(position(&result, label).is_some());
        replay.press(Key::Enter);
    }
    assert_eq!(replay.editor.session.revision(), revision + 2);
    replay.click("Sensor");
    assert_eq!(replay.editor.session.revision(), revision + 3);
    assert!(
        position(
            &replay.draw(vec![]),
            "Turn off Sensor to make the collider solid."
        )
        .is_some()
    );

    replay.click("Add Component");
    let choice = replay.draw(vec![Event::Text("circle collider".to_owned())]);
    assert!(position(&choice, "Circle Collider 2D").is_some());
    replay.press(Key::Enter);
    assert_eq!(replay.editor.session.revision(), revision + 3);
    replay.press(Key::Escape);
    let edited = replay.editor.session.manifest_json()?;
    replay.editor.apply_edit(EditCommand::Undo {})?;
    let original_shape = scene_entities(&replay.editor.session, SCENE)
        .unwrap()
        .entities[1]
        .components
        .collider_2d()
        .unwrap();
    assert!(!original_shape.sensor);
    replay.editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, edited);

    let reopened = EditSession::read_manifest(edited.as_slice())?;
    let records = &scene_entities(&reopened, SCENE).unwrap().entities[1].components;
    assert!(records.get(CIRCLE_COLLIDER_2D_ID).is_none());
    let collider = records.collider_2d().unwrap();
    assert!(matches!(collider.shape, ColliderShape2d::Box { .. }));
    assert!(collider.sensor);
    assert!(records.character_body_2d().unwrap().enabled);
    assert_eq!(records.top_down_movement().unwrap().speed, 4.0);
    Ok(())
}

#[test]
fn movement_prerequisites_add_only_the_body_or_shape_chosen_in_the_inspector() -> anyhow::Result<()>
{
    let mut replay = Replay::from_manifest(
        br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
                "projection":"orthographic","geometry":{"type":"entities","entities":[
                    {"id":"actor","name":"Actor","components":[
                        {"type":"zeph/top-down-movement","version":1,"fields":{"speed":2.5}}
                    ]}
                ]}}]
        }"#,
    )?;
    let before = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    replay.click("Add Character Body 2D");
    let body_only = replay.editor.session.manifest_json()?;
    let scene = |session: &EditSession| scene_entities(session, SCENE).unwrap().entities[0].clone();
    let actor = scene(&replay.editor.session);
    assert!(actor.components.character_body_2d().unwrap().enabled);
    assert!(actor.components.collider_2d().is_none());
    assert_eq!(replay.editor.session.revision(), revision + 1);

    replay.click("Add Circle Collider 2D");
    let actor = scene(&replay.editor.session);
    assert!(matches!(
        actor.components.collider_2d().unwrap().shape,
        ColliderShape2d::Circle { .. }
    ));
    assert_eq!(actor.behavior_motor_2d_speed(), Some(2.5));
    assert_eq!(replay.editor.session.revision(), revision + 2);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, body_only);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, before);
    replay.editor.apply_edit(EditCommand::Redo {})?;
    replay.click("Add Box Collider 2D");
    let actor = scene(&replay.editor.session);
    assert!(matches!(
        actor.components.collider_2d().unwrap().shape,
        ColliderShape2d::Box { .. }
    ));
    assert_eq!(actor.behavior_motor_2d_speed(), Some(2.5));
    replay.click("Enabled");
    assert_eq!(
        scene(&replay.editor.session).behavior_motor_2d_speed(),
        None
    );
    replay.click("Enable Character Body 2D");
    replay.click("Sensor");
    assert_eq!(
        scene(&replay.editor.session).behavior_motor_2d_speed(),
        None
    );
    replay.click("Sensor");
    let edited = replay.editor.session.manifest_json()?;
    let reopened = EditSession::read_manifest(edited.as_slice())?;
    let restored = scene(&reopened);
    assert_eq!(restored.behavior_motor_2d_speed(), Some(2.5));
    assert_eq!(
        restored.components.collider_2d(),
        actor.components.collider_2d()
    );
    assert_eq!(
        restored.components.character_body_2d(),
        actor.components.character_body_2d()
    );
    Ok(())
}

#[test]
fn rigid_body_3d_picker_and_collider_prerequisite_use_ordinary_history() -> anyhow::Result<()> {
    let mut replay = Replay::new()?;
    let before = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    replay.click("Add Component");
    let filtered = replay.draw(vec![Event::Text("physics 3d rigid body".to_owned())]);
    assert!(position(&filtered, "Physics 3D").is_some());
    assert!(position(&filtered, "Rigid Body 3D").is_some());
    replay.press(Key::Enter);

    let records = |session: &EditSession| {
        scene_entities(session, SCENE).unwrap().entities[0]
            .components
            .clone()
    };
    let body = records(&replay.editor.session);
    assert_eq!(body.rigid_body_3d().unwrap().gravity_scale, 1.0);
    assert!(!body.has_box_collider_3d());
    assert_eq!(replay.editor.session.revision(), revision + 1);
    let staged = replay.editor.session.manifest_json()?;
    assert!(position(&replay.draw(vec![]), "Gravity Scale").is_some());

    replay.click("Add Box Collider 3D");
    assert!(records(&replay.editor.session).has_box_collider_3d());
    assert!(position(&replay.draw(vec![]), "Add Box Collider 3D").is_none());
    assert_eq!(replay.editor.session.revision(), revision + 2);
    let active = replay.editor.session.manifest_json()?;
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, staged);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, before);
    replay.editor.apply_edit(EditCommand::Redo {})?;
    replay.editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, active);
    let reopened = EditSession::read_manifest(active.as_slice())?;
    let restored = records(&reopened);
    assert_eq!(restored.rigid_body_3d(), body.rigid_body_3d());
    assert!(restored.has_box_collider_3d());
    Ok(())
}

#[test]
fn component_removal_menu_includes_scene_attachments_in_a_mixed_selection() -> anyhow::Result<()> {
    let mut replay = Replay::from_manifest(br#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "hdr":{"local_lights":[{"name":"Key","attached_to":"wall",
                "position":[0,2,0],"color":[1,1,1],"intensity":4,"range":6}]},
            "cameras":{"play":"follow","views":[{"id":"follow","name":"Follow","attached_to":"camera",
                "pose":{"target":[0,0,0],"yaw":0,"pitch":0,"distance":5,"projection":"perspective","orthographic_depth":0,"fov_y_degrees":54}}]},
            "geometry":{"type":"entities","entities":[
                {"id":"actor","name":"Player"},
                {"id":"wall","name":"Wall","transform":{"translation":[-3,0,0]},"visual":{"type":"cube"}},
                {"id":"pad","name":"Pad","transform":{"translation":[3,0,0]},"visual":{"type":"cube"}},
                {"id":"camera","name":"Camera","transform":{"translation":[0,3,7]}},
                {"id":"other","name":"Other","transform":{"translation":[0,-1,0],"scale":[10,1,10]},"visual":{"type":"cube"}}
            ],"character":{"actor":"actor","colliders":[{"entity":"wall"},{"entity":"pad","trigger":true},{"entity":"other"}]},
              "particle_emitters":{"pad":{},"other":{}}}}]
    }"#)?;
    let scene = scene_entities(&replay.editor.session, SCENE)
        .unwrap()
        .clone();
    for (id, additive) in [("wall", false), ("pad", true), ("camera", true)] {
        assert!(
            replay
                .editor
                .entities
                .select_entity(SCENE, &scene, Some(id), additive)
        );
    }
    replay.width = 225.0;
    let original = replay.editor.session.manifest_json()?;
    for label in [
        "Character Collider (Wall)",
        "Character Trigger (Pad)",
        "Particle Emitter (Pad)",
        "Camera Follow (Camera)",
        "Light Key (Wall)",
    ] {
        replay.click("Remove Component");
        let menu = replay.draw(vec![]);
        assert!(position(&menu, "Character Collider (Other)").is_none());
        assert!(position(&menu, "Particle Emitter (Other)").is_none());
        replay.click(label);
    }
    let project = replay.editor.session.project();
    assert!(project.scenes[0].cameras.views.is_empty());
    assert_eq!(project.scenes[0].cameras.play, None);
    assert!(project.scenes[0].local_lights().unwrap().is_empty());
    let scene = project.scenes[0].entities().unwrap();
    let character = scene.character.as_ref().unwrap();
    assert_eq!(character.actor, "actor");
    assert_eq!(character.colliders.len(), 1);
    assert_eq!(character.colliders[0].entity, "other");
    assert_eq!(
        scene.particle_emitters.keys().collect::<Vec<_>>(),
        ["other"]
    );
    let removed = replay.editor.session.manifest_json()?;
    for _ in 0..5 {
        replay.editor.apply_edit(EditCommand::Undo {})?;
    }
    assert_eq!(replay.editor.session.manifest_json()?, original);
    for _ in 0..5 {
        replay.editor.apply_edit(EditCommand::Redo {})?;
    }
    assert_eq!(replay.editor.session.manifest_json()?, removed);
    EditSession::read_manifest(removed.as_slice())?;
    Ok(())
}

#[test]
fn rigid_body_3d_picker_blocks_checkpoint_activation_but_leaves_the_staged_body()
-> anyhow::Result<()> {
    let mut replay = Replay::from_manifest(br#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"marker","name":"Checkpoint","components":[{"type":"zeph/rigid-body-3d","version":1}]},
                {"id":"actor","name":"Character"},
                {"id":"spawn","name":"Spawn"}
            ],"character":{"actor":"actor","colliders":[],"checkpoints":[{"entity":"marker","spawn":"spawn"}]}}}]
    }"#)?;
    let before = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    replay.click("Add Box Collider 3D");
    assert_eq!(replay.editor.session.revision(), revision);
    replay.click("Add Component");
    let filtered = replay.draw(vec![Event::Text("box collider 3d".to_owned())]);
    assert!(position(&filtered, "Box Collider 3D").is_some());
    replay.press(Key::Enter);
    assert_eq!(replay.editor.session.revision(), revision);
    assert_eq!(replay.editor.session.manifest_json()?, before);
    Ok(())
}

#[test]
fn gameplay_state_machine_is_authored_and_restored_by_inspector_history() -> anyhow::Result<()> {
    let mut replay = Replay::from_manifest(
        br#"{
        "version":1,"title":"Project","default_scene":"workshop",
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "projection":"orthographic","geometry":{"type":"entities",
            "gameplay_values":{"awake":false,"state_text":"Waiting"},"entities":[
                {"id":"sentry","name":"Sentry"},
                {"id":"west-pad","name":"West pad","components":[
                    {"type":"zeph/box-collider-2d","version":1,"fields":{"sensor":true}}
                ]},
                {"id":"east-pad","name":"East pad","components":[
                    {"type":"zeph/circle-collider-2d","version":1,"fields":{"sensor":true}}
                ]}
            ]}}]
    }"#,
    )?;
    replay
        .context
        .all_styles_mut(|style| style.animation_time = 0.0);
    let read = |session: &EditSession| {
        scene_entities(session, SCENE).unwrap().entities[0]
            .components
            .behavior_state_machine()
            .cloned()
    };
    let revision = replay.editor.session.revision();
    replay.click("Add Component");
    let filtered = replay.draw(vec![Event::Text("gameplay state machine".into())]);
    assert!(position(&filtered, "Gameplay").is_some());
    assert!(position(&filtered, "Gameplay State Machine").is_some());
    replay.press(Key::Enter);
    assert_eq!(replay.editor.session.revision(), revision + 1);
    assert_eq!(
        read(&replay.editor.session),
        Some(BehaviorStateMachine::default())
    );

    replay.click("None");
    let outputs = replay.draw(vec![]);
    assert!(position(&outputs, "awake").is_none());
    replay.click("state_text");
    replay.click("Add entry write");
    replay.click("On");
    replay.click("Hold");
    replay.click("Ping-pong");
    replay.click("Add state");
    replay.click("Add transition");
    replay.click("Elapsed ticks");
    replay.click("Sensor event");
    replay.click("West pad");
    replay.click("East pad");
    replay.click("On enter");
    assert!(position(&replay.draw(vec![]), "On interact").is_none());
    replay.click("On exit");
    replay.click("Add AND condition");
    replay.click("Elapsed ticks");
    replay.click("Variable equals");
    assert_eq!(replay.editor.session.revision(), revision + 1);
    replay.click("Apply behavior machine");
    let machine = read(&replay.editor.session).expect("authored machine");
    assert_eq!(replay.editor.session.revision(), revision + 2);
    assert_eq!(machine.state_variable.as_deref(), Some("state_text"));
    assert_eq!(machine.states.len(), 2);
    assert!(matches!(
        machine.states[0].motion,
        BehaviorMotion::PingPong { .. }
    ));
    assert_eq!(
        machine.states[0].on_enter[0].value,
        GameplayValue::Toggle(true)
    );
    assert_eq!(
        machine.transitions[0].when,
        BehaviorCondition::Trigger {
            entity: "east-pad".into(),
            phase: CharacterTriggerPhase::Exited,
        }
    );
    assert_eq!(
        machine.transitions[0].also,
        [BehaviorCondition::Equals {
            variable: "awake".into(),
            value: GameplayValue::Toggle(false),
        }]
    );

    replay.click("Add state");
    assert!(position(&replay.draw(vec![]), "State 3").is_some());
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(
        read(&replay.editor.session),
        Some(BehaviorStateMachine::default())
    );
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert!(read(&replay.editor.session).is_none());
    replay.editor.apply_edit(EditCommand::Redo {})?;
    replay.editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(read(&replay.editor.session), Some(machine.clone()));
    assert!(position(&replay.draw(vec![]), "State 3").is_none());

    let saved = replay.editor.session.manifest_json()?;
    assert_eq!(
        read(&EditSession::read_manifest(saved.as_slice())?),
        Some(machine)
    );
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
