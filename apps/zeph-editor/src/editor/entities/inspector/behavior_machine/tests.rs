use eframe::egui::{
    Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, vec2,
};
use zeph_asset::AssetId;
use zeph_render::{
    BehaviorMotorAction, CharacterTriggerPhase, IntegerComparison,
    editing::{EditCommand, EditSession},
};

use super::{super::Tree, *};

const SCENE: &str = "workshop";
const WEST: &str = "west-actor";
const EAST: &str = "east-actor";

struct Replay {
    session: EditSession,
    tree: Tree,
    inspector: Inspector,
    context: egui::Context,
    target: &'static str,
    previewing: bool,
}

impl Replay {
    fn new() -> Result<Self> {
        Self::from_manifest(
            br#"{
                "version":1,"title":"Project","default_scene":"workshop",
                "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
                    "projection":"orthographic","geometry":{"type":"entities",
                    "gameplay_values":{"awake":false,"west_text":"Waiting","east_text":"Waiting",
                        "default_score":0,"score":-2147483648,"spare_score":2147483647,"number":2.5},
                    "entities":[
                        {"id":"west-actor","name":"West actor"},
                        {"id":"east-actor","name":"East actor"},
                        {"id":"west-pad","name":"West pad","components":[
                            {"type":"zeph/box-collider-2d","version":1,"fields":{"sensor":true}}
                        ]},
                        {"id":"east-pad","name":"East pad","components":[
                            {"type":"zeph/circle-collider-2d","version":1,"fields":{"sensor":true}}
                        ]}
                    ]}}]
            }"#,
        )
    }

    fn from_manifest(source: &[u8]) -> Result<Self> {
        let session = EditSession::read_manifest(source)?;
        let context = egui::Context::default();
        context.all_styles_mut(|style| style.animation_time = 0.0);
        Ok(Self {
            session,
            tree: Tree::default(),
            inspector: Inspector::default(),
            context,
            target: WEST,
            previewing: false,
        })
    }

    fn draw(&mut self, events: Vec<Event>) -> (Option<InspectorEdit>, FullOutput) {
        let project = self.session.project();
        let scene = self
            .session
            .inspect_scene(SCENE)
            .unwrap()
            .scene
            .entities()
            .unwrap();
        self.tree.refresh(scene);
        let entity = scene
            .entities
            .iter()
            .find(|row| row.id == self.target)
            .unwrap();
        let selection = SelectionView::new(
            SCENE,
            scene,
            entity,
            &self.tree,
            std::slice::from_ref(&entity.id),
        )
        .expect("selected actor");
        let mut edit = None;
        let output = self.context.run_ui(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 1000.0))),
                events,
                ..Default::default()
            },
            |ui| {
                ui.push_id(self.target, |ui| {
                    edit = self
                        .inspector
                        .show(ui, &selection, Some(project), "", self.previewing);
                });
            },
        );
        (edit, output)
    }

    fn click(&mut self, label: &str) -> Option<InspectorEdit> {
        let pos =
            position(&self.draw(vec![]).1, label).unwrap_or_else(|| panic!("missing {label:?}"));
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.draw(vec![Event::PointerMoved(pos), button(true), button(false)])
            .0
    }

    fn apply(&mut self, label: &str) -> Result<()> {
        let Some(InspectorEdit::Apply(edit)) = self.click(label) else {
            panic!("expected an Inspector edit from {label:?}");
        };
        self.session.execute(edit)?;
        Ok(())
    }
}

#[test]
fn integer_threshold_inspector_edits_inline_and_shared_conditions() -> Result<()> {
    let mut replay = Replay::new()?;
    let mut graph = BehaviorStateMachine::default();
    graph.states.push(BehaviorState {
        name: "Ready".into(),
        motion: BehaviorMotion::Hold,
        motor_action_on_enter: None,
        on_enter: Vec::new(),
    });
    let equals = BehaviorCondition::Equals {
        variable: "score".into(),
        value: GameplayValue::Integer(i32::MIN),
    };
    graph.transitions.push(BehaviorTransition {
        from: graph.initial.clone(),
        to: "Ready".into(),
        when: equals.clone(),
        also: Vec::new(),
    });
    replay.session.execute(EditCommand::SetEntityProperty {
        scene: SCENE.into(),
        entities: vec![WEST.into()],
        property: EntityPropertyEdit::BehaviorStateMachine {
            value: Some(Box::new(graph)),
        },
    })?;
    replay.previewing = true;
    assert!(replay.click("Variable equals").is_none());
    assert!(position(&replay.draw(vec![]).1, "Integer at least").is_none());
    replay.previewing = false;
    assert!(replay.click("Variable equals").is_none());
    assert!(replay.click("Integer at least").is_none());
    assert!(replay.click("Add AND condition").is_none());
    assert!(replay.click("Elapsed ticks").is_none());
    assert!(replay.click("Integer at most").is_none());
    assert!(replay.click("default_score").is_none());
    let choices = replay.draw(vec![]).1;
    assert!(position(&choices, "score (Integer)").is_some());
    assert!(position(&choices, "number (Number)").is_none());
    assert!(position(&choices, "awake (Toggle)").is_none());
    assert!(replay.click("spare_score (Integer)").is_none());

    let revision = replay.session.revision();
    replay.apply("Apply behavior machine")?;
    assert_eq!(replay.session.revision(), revision + 1);
    let primary = BehaviorCondition::CompareInteger {
        variable: "score".into(),
        comparison: IntegerComparison::AtLeast,
        value: i32::MIN,
    };
    let additional = BehaviorCondition::CompareInteger {
        variable: "spare_score".into(),
        comparison: IntegerComparison::AtMost,
        value: i32::MAX,
    };
    let inline = |replay: &Replay| {
        components(&replay.session, WEST)
            .behavior_state_machine()
            .unwrap()
            .transitions[0]
            .clone()
    };
    assert_eq!(inline(&replay).when, primary);
    assert_eq!(
        inline(&replay).also.as_slice(),
        std::slice::from_ref(&additional)
    );
    assert_eq!(
        conditions::summary(&inline(&replay)).as_deref(),
        Some("score ≥ -2147483648\nAND spare_score ≤ 2147483647"),
    );
    replay.session.execute(EditCommand::Undo {})?;
    assert_eq!(inline(&replay).when, equals);
    assert!(inline(&replay).also.is_empty());
    replay.session.execute(EditCommand::Redo {})?;
    assert_eq!(inline(&replay).when, primary);

    assert!(replay.click("Save as shared gameplay graph").is_none());
    replay.apply("Create Shared Gameplay Graph")?;
    let id = AssetId::parse("behavior-graph/west-actor")?;
    assert!(replay.click("Shared graph definition").is_none());
    assert!(replay.click("Integer at least").is_none());
    assert!(replay.click("Integer greater than").is_none());
    assert!(replay.click("Integer at most").is_none());
    assert!(replay.click("Integer less than").is_none());
    replay.apply("Apply shared graph")?;
    let definition = |replay: &Replay| replay.session.project().behavior_graphs()[&id].clone();
    let binding = components(&replay.session, WEST);
    let binding = binding.behavior_graph_binding().unwrap();
    let edge = binding.resolve(&definition(&replay))?.transitions.remove(0);
    assert!(matches!(
        edge.when,
        BehaviorCondition::CompareInteger {
            comparison: IntegerComparison::GreaterThan,
            value: i32::MIN,
            ..
        }
    ));
    assert!(matches!(
        edge.also.as_slice(),
        [BehaviorCondition::CompareInteger {
            comparison: IntegerComparison::LessThan,
            value: i32::MAX,
            ..
        }]
    ));
    replay.session.execute(EditCommand::Undo {})?;
    let edge = binding.resolve(&definition(&replay))?.transitions.remove(0);
    assert_eq!(edge.when, primary);
    assert_eq!(edge.also, [additional]);
    replay.session.execute(EditCommand::Redo {})?;
    assert_ne!(binding.resolve(&definition(&replay))?.transitions[0], edge);
    Ok(())
}

fn position(output: &FullOutput, label: &str) -> Option<Pos2> {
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

fn components(session: &EditSession, actor: &str) -> zeph_render::components::ComponentSet {
    session
        .inspect_scene(SCENE)
        .unwrap()
        .scene
        .entities()
        .unwrap()
        .entities
        .iter()
        .find(|row| row.id == actor)
        .unwrap()
        .components
        .clone()
}

#[test]
fn player_input_picker_supports_both_3d_motors_and_shared_definition() -> Result<()> {
    let mut replay = Replay::from_manifest(
        br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
                "projection":"perspective","geometry":{"type":"entities",
                "character":{"actor":"west-actor","colliders":[]},
                "entities":[
                    {"id":"west-actor","name":"West actor"},
                    {"id":"east-actor","name":"East actor","components":[
                        {"type":"zeph/character-motor-3d","version":1}
                    ]}
                ]}}]
        }"#,
    )?;
    for entity in [WEST, EAST] {
        replay.session.execute(EditCommand::SetEntityProperty {
            scene: SCENE.into(),
            entities: vec![entity.into()],
            property: EntityPropertyEdit::BehaviorStateMachine {
                value: Some(Box::default()),
            },
        })?;
    }
    replay.target = EAST;
    assert!(replay.click("Hold").is_none());
    let output = replay.draw(vec![]).1;
    assert!(position(&output, "Move with 3D motor").is_some());
    assert!(replay.click("Player input").is_none());
    replay.apply("Apply behavior machine")?;
    assert!(
        components(&replay.session, EAST)
            .behavior_state_machine()
            .unwrap()
            .uses_player_input()
    );

    replay.target = WEST;
    assert!(replay.click("Hold").is_none());
    assert!(replay.click("Player input").is_none());
    replay.apply("Apply behavior machine")?;
    let west = components(&replay.session, WEST);
    assert!(west.behavior_state_machine().unwrap().uses_player_input());

    assert!(replay.click("Save as shared gameplay graph").is_none());
    replay.apply("Create Shared Gameplay Graph")?;
    replay.target = EAST;
    assert!(replay.click("Inline").is_none());
    assert!(replay.click("west-actor").is_none());
    replay.apply("Apply bindings")?;
    assert!(
        components(&replay.session, EAST)
            .behavior_graph_binding()
            .is_some()
    );

    replay.target = WEST;
    assert!(replay.click("Shared graph definition").is_none());
    assert!(replay.click("Player input").is_none());
    assert!(replay.click("Move with 3D motor").is_none());
    replay.apply("Apply shared graph")?;
    let id = AssetId::parse("behavior-graph/west-actor")?;
    let definition = &replay.session.project().behavior_graphs()[&id];
    assert!(definition.uses_motor_3d());
    assert!(!definition.uses_player_input());
    Ok(())
}

#[test]
fn motor_action_picker_supports_3d_actors_and_rejects_an_incompatible_shared_binding() -> Result<()>
{
    const DOOR: &str = "door";
    let mut replay = Replay::from_manifest(
        br#"{
            "version":1,"title":"Project","default_scene":"workshop",
            "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
                "projection":"perspective","geometry":{"type":"entities",
                "character":{"actor":"west-actor","colliders":[],"motor":{"jump_enabled":false}},
                "entities":[
                    {"id":"west-actor","name":"West actor"},
                    {"id":"east-actor","name":"East actor","components":[
                        {"type":"zeph/character-motor-3d","version":1}
                    ]},
                    {"id":"door","name":"Door"}
                ]}}]
        }"#,
    )?;
    for entity in [WEST, DOOR] {
        replay.session.execute(EditCommand::SetEntityProperty {
            scene: SCENE.into(),
            entities: vec![entity.into()],
            property: EntityPropertyEdit::BehaviorStateMachine {
                value: Some(Box::default()),
            },
        })?;
    }

    replay.target = DOOR;
    assert!(position(&replay.draw(vec![]).1, "No motor action").is_none());
    replay.target = WEST;
    assert!(replay.click("No motor action").is_none());
    assert!(replay.click("Jump").is_none());
    replay.apply("Apply behavior machine")?;
    let west = components(&replay.session, WEST);
    let graph = west.behavior_state_machine().unwrap();
    assert_eq!(
        graph.states[0].motor_action_on_enter,
        Some(BehaviorMotorAction::Jump)
    );
    assert_eq!(graph.states[0].motion, BehaviorMotion::Hold);
    assert!(replay.click("Save as shared gameplay graph").is_none());
    replay.apply("Create Shared Gameplay Graph")?;
    let id = AssetId::parse("behavior-graph/west-actor")?;

    replay.target = DOOR;
    replay.inspector.assign_graph(SCENE, DOOR, id.clone());
    let before = replay.session.revision();
    assert!(replay.click("Apply bindings").is_none());
    assert_eq!(replay.session.revision(), before);
    assert!(
        components(&replay.session, DOOR)
            .behavior_graph_binding()
            .is_none()
    );

    replay.target = EAST;
    replay.inspector.assign_graph(SCENE, EAST, id.clone());
    replay.apply("Apply bindings")?;
    assert!(replay.click("Shared graph definition").is_none());
    assert!(replay.click("Jump").is_none());
    assert!(replay.click("No motor action").is_none());
    replay.apply("Apply shared graph")?;
    assert!(!replay.session.project().behavior_graphs()[&id].uses_motor_action());
    replay.session.execute(EditCommand::Undo {})?;
    assert!(replay.session.project().behavior_graphs()[&id].uses_motor_action());
    replay.session.execute(EditCommand::Redo {})?;

    replay.target = DOOR;
    replay.inspector.assign_graph(SCENE, DOOR, id.clone());
    replay.apply("Apply bindings")?;
    assert!(replay.click("Shared graph definition").is_none());
    assert!(replay.click("No motor action").is_none());
    assert!(replay.click("Jump").is_none());
    let before = replay.session.revision();
    assert!(replay.apply("Apply shared graph").is_err());
    assert_eq!(replay.session.revision(), before);
    assert!(!replay.session.project().behavior_graphs()[&id].uses_motor_action());
    Ok(())
}

#[test]
fn shared_gameplay_graph_asset_assignment_requires_typed_per_actor_bindings() -> Result<()> {
    let mut replay = Replay::new()?;
    let inline = BehaviorStateMachine {
        initial: "Patrol".into(),
        states: ["Patrol", "Alert"]
            .map(|name| BehaviorState {
                name: name.into(),
                motion: BehaviorMotion::Hold,
                motor_action_on_enter: None,
                on_enter: Vec::new(),
            })
            .into(),
        transitions: vec![BehaviorTransition {
            from: "Patrol".into(),
            to: "Alert".into(),
            when: BehaviorCondition::Trigger {
                entity: "west-pad".into(),
                phase: CharacterTriggerPhase::Entered,
            },
            also: Vec::new(),
        }],
        state_variable: Some("west_text".into()),
    };
    replay.session.execute(EditCommand::SetEntityProperty {
        scene: SCENE.into(),
        entities: vec![WEST.into()],
        property: EntityPropertyEdit::BehaviorStateMachine {
            value: Some(Box::new(inline.clone())),
        },
    })?;
    let before = replay.session.revision();
    assert!(replay.click("Save as shared gameplay graph").is_none());
    replay.apply("Create Shared Gameplay Graph")?;
    assert_eq!(replay.session.revision(), before + 1);
    let graph = AssetId::parse("behavior-graph/west-actor")?;
    let west = components(&replay.session, WEST);
    assert!(west.behavior_state_machine().is_none());
    let west = west
        .behavior_graph_binding()
        .expect("sharing replaces inline");
    assert_eq!(
        west.resolve(&replay.session.project().behavior_graphs()[&graph])?,
        inline
    );

    replay.target = EAST;
    assert!(position(&replay.draw(vec![]).1, TITLE).is_none());
    let before = replay.session.revision();
    replay.inspector.assign_graph(SCENE, EAST, graph.clone());
    let output = replay.draw(vec![]).1;
    assert!(position(&output, "unmapped gameplay graph sensor slot \"west-pad\"").is_some());
    assert!(replay.click("Revert bindings").is_none());
    assert!(position(&replay.draw(vec![]).1, TITLE).is_none());

    replay.inspector.assign_graph(SCENE, EAST, graph.clone());
    replay.target = WEST;
    replay.draw(vec![]);
    replay.target = EAST;
    assert!(position(&replay.draw(vec![]).1, TITLE).is_none());

    replay.inspector.assign_graph(SCENE, EAST, graph.clone());
    let output = replay.draw(vec![]).1;
    assert!(position(&output, "unmapped gameplay graph sensor slot \"west-pad\"").is_some());
    assert!(replay.click("Apply bindings").is_none());
    assert!(
        components(&replay.session, EAST)
            .behavior_graph_binding()
            .is_none()
    );
    assert_eq!(replay.session.revision(), before);
    assert!(replay.click("Choose…").is_none());
    assert!(replay.click("East pad").is_none());
    let output = replay.draw(vec![]).1;
    assert!(
        position(
            &output,
            "unmapped gameplay graph variable slot \"west_text\""
        )
        .is_some()
    );
    assert!(replay.click("Choose…").is_none());
    assert!(position(&replay.draw(vec![]).1, "awake").is_none());
    assert!(replay.click("east_text").is_none());
    replay.apply("Apply bindings")?;
    let east = components(&replay.session, EAST);
    let east = east.behavior_graph_binding().expect("typed assignment");
    assert_eq!(east.graph, graph);
    assert_eq!(east.sensors["west-pad"], "east-pad");
    assert_eq!(east.variables["west_text"], "east_text");
    assert_eq!(replay.session.revision(), before + 1);
    replay.session.execute(EditCommand::Undo {})?;
    assert!(
        components(&replay.session, EAST)
            .get(BEHAVIOR_STATE_MACHINE_ID)
            .is_none()
    );
    replay.session.execute(EditCommand::Redo {})?;
    assert_eq!(
        components(&replay.session, EAST).behavior_graph_binding(),
        Some(east)
    );

    assert!(replay.click("Shared graph definition").is_none());
    assert!(replay.click("Add state").is_none());
    replay.apply("Apply shared graph")?;
    let definition = &replay.session.project().behavior_graphs()[&graph];
    assert_eq!(west.resolve(definition)?.states.len(), 3);
    assert_eq!(east.resolve(definition)?.states.len(), 3);
    let detached = east.resolve(definition)?;
    assert!(replay.click("west-actor").is_none());
    assert!(replay.click("Inline").is_none());
    replay.apply("Make inline copy")?;
    let east_components = components(&replay.session, EAST);
    assert!(east_components.behavior_graph_binding().is_none());
    assert_eq!(east_components.behavior_state_machine(), Some(&detached));
    replay.session.execute(EditCommand::Undo {})?;
    assert_eq!(
        components(&replay.session, EAST).behavior_graph_binding(),
        Some(east)
    );
    replay.session.execute(EditCommand::Redo {})?;
    assert_eq!(
        components(&replay.session, EAST).behavior_state_machine(),
        Some(&detached)
    );
    Ok(())
}
