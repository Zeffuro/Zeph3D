use std::{path::Path, time::Duration};

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
use zeph_asset::AssetId;
use zeph_render::{
    AnimationPlayback, EntityScene, EntityVisual, SceneRenderer,
    editing::{EditCommand, EditSession, EntityAxis, EntityPropertyEdit, EntityTransformField},
};
use zeph_rhi::Extent;

use super::*;
use crate::editor::{play::Command as PlayCommand, scene_entities};

const SCENE: &str = "workshop";
const MANIFEST: &[u8] = br#"{
    "version":1,"title":"Project","default_scene":"workshop",
    "scenes":[
      {"id":"workshop","title":"Workshop","background":[0,0,0],
       "geometry":{"type":"entities","entities":[
         {"id":"cube","name":"Cube","visual":{"type":"cube"},
          "transform":{"translation":[0.25,0.5,0]},
          "components":[{"type":"zeph/visual-offset","version":1,"fields":{"x":1.75}}]},
         {"id":"peer","name":"Peer","visual":{"type":"cube"},"transform":{"translation":[1.5,0.5,0]}}
       ]}},
      {"id":"other","title":"Other","background":[0,0,0],"geometry":{"type":"triangle"}}
    ]
}"#;

struct Replay {
    editor: Editor,
    context: egui::Context,
    time: f64,
}

impl Replay {
    fn new() -> Result<Self> {
        Ok(Self {
            editor: Editor::from_session(
                EditSession::read_manifest(MANIFEST)?,
                Path::new("."),
                None,
            ),
            context: egui::Context::default(),
            time: 0.0,
        })
    }

    fn draw(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.draw_focused(events, true)
    }

    fn draw_focused(&mut self, events: Vec<Event>, focused: bool) -> egui::FullOutput {
        self.time += 1.0 / 60.0;
        self.context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 1300.0))),
                time: Some(self.time),
                events,
                focused,
                ..Default::default()
            },
            |ui| self.editor.inspector(ui),
        )
    }

    fn origin(&mut self, label: &str) -> Pos2 {
        self.origin_matching(|text| text == label)
    }

    fn click(&mut self, label: &str) {
        let pos = self.origin(label);
        self.draw(vec![
            Event::PointerMoved(pos),
            button(pos, true),
            button(pos, false),
        ]);
    }

    fn origin_matching(&mut self, matches: impl Fn(&str) -> bool) -> Pos2 {
        fn find(shape: &egui::Shape, matches: &impl Fn(&str) -> bool) -> Option<Pos2> {
            match shape {
                egui::Shape::Text(text) if matches(text.galley.text()) => {
                    Some(text.visual_bounding_rect().center())
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, matches)),
                _ => None,
            }
        }
        self.draw(vec![])
            .shapes
            .iter()
            .find_map(|shape| find(&shape.shape, &matches))
            .expect("Inspector number is missing")
    }

    fn start_drag(&mut self, origin: Pos2) -> Pos2 {
        self.draw(vec![Event::PointerMoved(origin), button(origin, true)]);
        self.draw(vec![Event::PointerMoved(origin + vec2(12.0, 0.0))]);
        let held = origin + vec2(24.0, 0.0);
        self.draw(vec![Event::PointerMoved(held)]);
        assert!(self.editor.inspector_drag && self.editor.session.has_active_transaction());
        assert!(!self.editor.session.is_dirty() && !self.editor.session.can_undo());
        held
    }

    fn scene(&self) -> &EntityScene {
        scene_entities(&self.editor.session, SCENE).unwrap()
    }

    fn offset(&self) -> f32 {
        self.scene().entities[0].components.visual_offset()[0]
    }

    fn vertices(&self) -> Result<Vec<[f32; 4]>> {
        let project = self.editor.session.project();
        let mut renderer = SceneRenderer::authored(project, project.scene_index(Some(SCENE))?)?;
        let frame = renderer.frame_at_current_pose(
            project,
            Extent {
                width: 640,
                height: 480,
            },
            Duration::ZERO,
        )?;
        Ok(frame
            .vertices
            .iter()
            .map(|vertex| vertex.clip_position)
            .collect())
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn marker_apply_and_mixed_playback_each_commit_one_visual_edit() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let scene_id = "entity-workshop";
    let ids = ["left-marker", "right-marker"];
    let mut session = EditSession::load(&root)?;
    session.execute(EditCommand::SetEntityProperty {
        scene: scene_id.to_owned(),
        entities: ids.map(str::to_owned).into(),
        property: EntityPropertyEdit::Visual {
            value: Some(EntityVisual::Skinned {
                asset: AssetId::parse("anim/signal-arm")?,
                playback: AnimationPlayback::default(),
                markers: Vec::new(),
            }),
        },
    })?;
    let mut replay = Replay {
        editor: Editor::from_session(session, &root, None),
        context: egui::Context::default(),
        time: 0.0,
    };
    replay.editor.select(scene_id.to_owned());
    replay.editor.refresh_entities(Some(ids[0]));
    let before_marker = replay.editor.session.manifest_json()?;
    let revision = replay.editor.session.revision();
    replay.click("Add marker");
    assert_eq!(replay.editor.session.revision(), revision);
    replay.click("Apply markers");
    let with_marker = replay.editor.session.manifest_json()?;
    assert_eq!(replay.editor.session.revision(), revision + 1);
    assert_ne!(with_marker, before_marker);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, before_marker);
    replay.editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, with_marker);

    let scene = scene_entities(&replay.editor.session, scene_id)
        .unwrap()
        .clone();
    assert!(
        replay
            .editor
            .entities
            .select_entity(scene_id, &scene, Some(ids[1]), true)
    );
    replay.click("Loop clips");
    replay.click("Apply playback");
    assert_eq!(replay.editor.session.revision(), revision + 2);
    let scene = scene_entities(&replay.editor.session, scene_id).unwrap();
    for (index, id) in ids.into_iter().enumerate() {
        let entity = scene
            .entities
            .iter()
            .find(|entity| entity.id == id)
            .unwrap();
        let Some(EntityVisual::Skinned {
            playback, markers, ..
        }) = &entity.visual
        else {
            panic!("expected skinned visual for {id}");
        };
        assert!(!playback.looping);
        assert_eq!(markers.len(), usize::from(index == 0));
    }
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, with_marker);
    replay.editor.change_play(PlayCommand::Start)?;
    replay.editor.change_play(PlayCommand::Pause)?;
    let report = replay.editor.inspect_play_frame()?;
    assert_eq!(report["entity_animation_events"]["tracks"][0]["emitted"], 0);
    replay.editor.change_play(PlayCommand::Step)?;
    let report = replay.editor.inspect_play_frame()?;
    let events = &report["entity_animation_events"];
    assert_eq!(events["tick"], 1);
    let tracks = events["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0]["entity"], ids[0]);
    assert_eq!(tracks[0]["emitted"], 1);
    assert_eq!(tracks[0]["recent"][0]["name"], "marker");
    assert_eq!(replay.editor.inspect_play_frame()?, report);
    Ok(())
}

#[test]
fn component_drag_changes_draws_while_held_and_commits_the_release_position() -> Result<()> {
    let mut replay = Replay::new()?;
    let initial = replay.editor.session.manifest_json()?;
    let vertices = replay.vertices()?;
    let revision = replay.editor.session.revision();
    let origin = replay.origin_matching(|text| text.ends_with(" scene units"));
    let held = replay.start_drag(origin);
    let held_offset = replay.offset();
    assert!(held_offset > 1.75);
    assert_ne!(replay.vertices()?, vertices);
    assert_eq!(replay.editor.session.revision(), revision);
    replay.editor.preview_pending = false;
    replay.draw(vec![]);
    assert!(!replay.editor.preview_pending);

    let final_position = held + vec2(10.0, 0.0);
    replay.draw(vec![
        Event::PointerMoved(final_position),
        button(final_position, false),
    ]);
    assert!(replay.offset() > held_offset);
    assert!(!replay.editor.has_gesture());
    assert_eq!(replay.editor.session.revision(), revision + 1);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.editor.session.manifest_json()?, initial);
    assert!(!replay.editor.session.can_undo());
    Ok(())
}

#[test]
fn mixed_transform_drag_restores_all_targets_on_escape_and_return_to_origin() -> Result<()> {
    let mut replay = Replay::new()?;
    let baseline = replay.scene().clone();
    assert!(
        replay
            .editor
            .entities
            .select_entity(SCENE, &baseline, Some("peer"), true)
    );
    let origin = replay.origin("—");
    let held = replay.start_drag(origin);
    assert_ne!(replay.scene(), &baseline);
    assert_eq!(
        replay.scene().entities[0].transform.translation[0],
        replay.scene().entities[1].transform.translation[0]
    );
    replay.draw(vec![Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    assert!(!replay.editor.has_gesture());
    assert_eq!(replay.scene(), &baseline);
    let later = held + vec2(10.0, 0.0);
    replay.draw(vec![Event::PointerMoved(later), button(later, false)]);
    assert_eq!(replay.scene(), &baseline);
    assert!(!replay.editor.session.can_undo());
    replay.draw(vec![Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);

    let origin = replay.origin("—");
    replay.start_drag(origin);
    replay.draw(vec![Event::PointerMoved(origin)]);
    assert_eq!(replay.scene(), &baseline);
    replay.draw(vec![button(origin, false)]);
    assert!(!replay.editor.has_gesture());
    assert!(!replay.editor.session.can_undo());
    Ok(())
}

#[test]
fn losing_focus_or_switching_scenes_discards_the_preview() -> Result<()> {
    let mut replay = Replay::new()?;
    let baseline = replay.scene().clone();
    let origin = replay.origin("0.25");
    replay.start_drag(origin);
    replay.draw_focused(vec![], false);
    assert_eq!(replay.scene(), &baseline);
    assert!(!replay.editor.session.has_active_transaction());
    replay.draw(vec![button(origin, false)]);

    let origin = replay.origin("0.25");
    replay.start_drag(origin);
    replay.editor.select("other".to_owned());
    assert_eq!(replay.editor.selected, "other");
    assert_eq!(replay.scene(), &baseline);
    assert!(!replay.editor.session.has_active_transaction());
    assert!(!replay.editor.session.can_undo());
    Ok(())
}

#[test]
fn coalesced_press_motion_and_release_commit_the_pressed_number() -> Result<()> {
    let mut replay = Replay::new()?;
    let baseline = replay.scene().clone();
    let origin = replay.origin("0.25");
    let release = origin + vec2(72.0, 0.0);
    replay.draw(vec![
        Event::PointerMoved(origin),
        button(origin, true),
        Event::PointerMoved(release),
        button(release, false),
        Event::PointerMoved(origin + vec2(95.0, 0.0)),
    ]);
    assert!(!replay.editor.has_gesture());
    let entity = &replay.scene().entities[0];
    assert!((entity.transform.translation[0] - 3.85).abs() <= 0.06);
    assert_eq!(entity.transform.translation[1..], [0.5, 0.0]);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.scene(), &baseline);
    assert!(!replay.editor.session.can_undo());
    Ok(())
}

#[test]
fn drag_keeps_the_pressed_field_when_first_motion_leaves_it() -> Result<()> {
    let mut replay = Replay::new()?;
    let baseline = replay.scene().clone();
    let origin = replay.origin("0.25");
    let outside = origin + vec2(140.0, 0.0);
    replay.draw(vec![
        Event::PointerMoved(origin),
        button(origin, true),
        Event::PointerMoved(outside),
    ]);
    assert!(replay.editor.has_gesture());
    assert!(!replay.editor.session.can_undo());
    let current = replay.scene().entities[0].transform.translation;
    assert!(current[0] > 6.0);
    assert_eq!(current[1..], [0.5, 0.0]);
    replay.draw(vec![button(outside, false)]);
    assert!(!replay.editor.has_gesture());
    assert_eq!(replay.scene().entities[0].transform.translation, current);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.scene(), &baseline);
    assert!(!replay.editor.session.can_undo());

    let x_position = replay.origin("0.25");
    let y_position =
        replay.origin_matching(|text| text.parse::<f32>().is_ok_and(|value| value == 0.5));
    replay.draw(vec![
        Event::PointerMoved(y_position),
        button(y_position, true),
        Event::PointerMoved(x_position),
    ]);
    assert!(replay.editor.has_gesture());
    let current = replay.scene().entities[0].transform.translation;
    assert_eq!(current[0], 0.25);
    assert!(current[1] < 0.5);
    replay.draw(vec![button(x_position, false)]);
    replay.editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(replay.scene(), &baseline);
    Ok(())
}

#[test]
fn invalid_preview_restores_the_original_scene_and_reports_the_error() -> Result<()> {
    let mut replay = Replay::new()?;
    let baseline = replay.scene().clone();
    assert!(
        replay
            .editor
            .entities
            .select_entity(SCENE, &baseline, Some("peer"), true)
    );
    let preview_scale = |value| InspectorEdit::Drag {
        update: DragUpdate::Preview(EntityPropertyEdit::Transform {
            property: EntityTransformField::Scale,
            axis: EntityAxis::X,
            value,
        }),
        released: false,
    };
    replay.editor.update_inspector(Some(preview_scale(1.5)));
    assert_ne!(replay.scene(), &baseline);
    replay.editor.update_inspector(Some(preview_scale(0.0)));
    assert_eq!(replay.scene(), &baseline);
    assert!(!replay.editor.session.has_active_transaction());
    assert!(!replay.editor.session.can_undo());
    assert!(
        replay
            .editor
            .error
            .as_deref()
            .is_some_and(|error| error.contains("nonzero"))
    );
    Ok(())
}
