use std::{path::Path, sync::Arc};

use zeph_asset::AssetId;
use zeph_render::{
    AnimationCondition, AnimationControllerSpeed, AnimationPlayback, AnimationSpeedComparison,
    editing::{EditCommand, EditSession},
};

use super::*;
use crate::editor::{
    Editor,
    entities::{InspectorAssets, InspectorMode},
};

const SCENE: &str = "entity-workshop";
const ENTITY: &str = "left-marker";

#[test]
fn animation_state_machine_is_added_through_the_visual_inspector_in_one_edit() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&root)?;
    let asset = AssetId::parse("anim/gltf-signal-arm")?;
    session.execute(EditCommand::SetEntityProperty {
        scene: SCENE.into(),
        entities: vec![ENTITY.into()],
        property: EntityPropertyEdit::Visual {
            value: Some(EntityVisual::Skinned {
                asset: asset.clone(),
                playback: AnimationPlayback {
                    clip: 1,
                    looping: false,
                    ..Default::default()
                },
                markers: Vec::new(),
            }),
        },
    })?;
    let catalog: Arc<[AssetId]> = Arc::from([asset]);
    let mut editor = Editor::from_session(session, &root, None);
    editor.select(SCENE.into());
    editor.entities.refresh(
        SCENE,
        editor.session.inspect_scene(SCENE)?.scene.entities(),
        Some(ENTITY),
    );
    let context = egui::Context::default();
    context.all_styles_mut(|style| style.animation_time = 0.0);
    let draw = |editor: &mut Editor, events, playing: bool| {
        let session = &editor.session;
        let project = session.project();
        let scene = session
            .inspect_scene(SCENE)
            .unwrap()
            .scene
            .entities()
            .unwrap();
        let mut edit = None;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(420.0, 1500.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let (_, added) = editor.entities.inspector_header(
                    ui,
                    SCENE,
                    scene,
                    InspectorMode::Idle,
                    !playing,
                    Some(project),
                );
                edit = editor
                    .entities
                    .inspector(
                        ui,
                        SCENE,
                        scene,
                        InspectorAssets {
                            project: Some(project),
                            project_root: None,
                            meshes: &Default::default(),
                            textures: None,
                            previews: None,
                            scripts: None,
                            plugins: None,
                            script_details: None,
                            materials: project.materials(),
                            animation: Some(AnimationAssets {
                                catalog: &catalog,
                                project,
                                revision: session.revision(),
                                playing,
                            }),
                            extensions: None,
                        },
                        InspectorMode::Idle,
                    )
                    .or_else(|| added.map(InspectorEdit::Apply));
            },
        );
        (edit, output)
    };
    let click = |editor: &mut Editor, label: &str| {
        let (_, output) = draw(editor, Vec::new(), false);
        let pos = position(&output, label)
            .unwrap_or_else(|| panic!("missing Inspector control {label:?}"));
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(
            editor,
            vec![egui::Event::PointerMoved(pos), button(true), button(false)],
            false,
        )
        .0
    };
    assert!(click(&mut editor, "Animation State Machine").is_none());
    assert!(read_machine(&editor.session).is_none());
    let Some(InspectorEdit::Apply(edit)) = click(&mut editor, "Add Animation State Machine") else {
        panic!("expected one normal Inspector edit for adding the machine");
    };
    editor.apply_edit(edit)?;
    let machine = read_machine(&editor.session).expect("applied state machine");
    assert_eq!(machine.states.len(), 1);
    assert_eq!(machine.initial, machine.states[0].name);
    assert_eq!(machine.states[0].clip, "Counter Signal");
    assert!(!machine.states[0].looping);
    assert_eq!(machine.states[0].playback_speed, 1.0);

    let set_speed = |editor: &mut Editor, value: &str| {
        assert!(click(editor, "×").is_none());
        draw(editor, Vec::new(), false);
        for character in value.chars() {
            draw(editor, vec![egui::Event::Text(character.into())], false);
        }
        draw(
            editor,
            [true, false]
                .into_iter()
                .map(|pressed| egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .collect(),
            false,
        );
    };
    let history = editor.session.undo_history().len();
    assert!(click(&mut editor, "Counter Signal").is_none());
    draw(&mut editor, Vec::new(), false);
    let (edit, output) = draw(&mut editor, vec![egui::Event::Text("wide".into())], false);
    assert!(edit.is_none());
    assert!(position(&output, "Wide Sweep").is_some());
    assert!(click(&mut editor, "Wide Sweep").is_none());
    assert_eq!(read_machine(&editor.session).as_ref(), Some(&machine));
    set_speed(&mut editor, "0.5");
    let Some(InspectorEdit::Apply(edit)) = click(&mut editor, "Apply state machine") else {
        panic!("expected one Inspector edit for changing playback speed");
    };
    editor.apply_edit(edit)?;
    let mut slower = machine.clone();
    slower.states[0].clip = "Wide Sweep".into();
    slower.states[0].playback_speed = 0.5;
    assert_eq!(read_machine(&editor.session).as_ref(), Some(&slower));
    assert_eq!(editor.session.undo_history().len(), history + 1);
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(read_machine(&editor.session).as_ref(), Some(&machine));
    editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(read_machine(&editor.session).as_ref(), Some(&slower));
    editor.apply_edit(EditCommand::Undo {})?;

    set_speed(&mut editor, "0");
    let (_, output) = draw(&mut editor, Vec::new(), false);
    assert!(position(&output, "Playback speed").is_some());
    assert!(
        position(
            &output,
            "animation state \"State 1\" playback speed must be finite and positive"
        )
        .is_some()
    );
    assert!(click(&mut editor, "Apply state machine").is_none());
    assert_eq!(editor.session.undo_history().len(), history);
    assert_eq!(read_machine(&editor.session).as_ref(), Some(&machine));
    assert!(click(&mut editor, "Revert").is_none());

    let (_, output) = draw(&mut editor, Vec::new(), false);
    assert!(position(&output, "Apply playback").is_none());
    let (_, output) = draw(&mut editor, Vec::new(), true);
    assert!(position(&output, "Apply state machine").is_none());
    assert!(click(&mut editor, "Add state").is_none());
    let (_, output) = draw(&mut editor, Vec::new(), false);
    assert!(position(&output, "State 2").is_some());
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(read_machine(&editor.session).is_none());
    editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(read_machine(&editor.session).as_ref(), Some(&machine));
    let (_, output) = draw(&mut editor, Vec::new(), false);
    assert!(position(&output, "State 1").is_some());
    assert!(position(&output, "State 2").is_none());
    editor.apply_edit(EditCommand::Undo {})?;
    let history = editor.session.undo_history().len();
    let choose_animator = |editor: &mut Editor| {
        assert!(click(editor, "Add Component").is_none());
        draw(editor, Vec::new(), false);
        let (_, output) = draw(editor, vec![egui::Event::Text("animator".into())], false);
        assert!(position(&output, "Animation State Machine").is_some());
        draw(
            editor,
            [true, false]
                .into_iter()
                .map(|pressed| egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .collect(),
            false,
        )
        .0
    };
    let edit = choose_animator(&mut editor);
    let Some(InspectorEdit::Apply(edit)) = edit else {
        panic!("expected Add Component to attach the animation state machine");
    };
    editor.apply_edit(edit)?;
    assert_eq!(editor.session.undo_history().len(), history + 1);
    assert_eq!(read_machine(&editor.session).as_ref(), Some(&machine));
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(read_machine(&editor.session).is_none());

    let id = AssetId::parse("animation-graph/inspector-signal")?;
    let mut graph = machine;
    graph.states[0].clip = "Signal".into();
    graph.transitions.push(AnimationTransition {
        from: graph.initial.clone(),
        to: graph.initial.clone(),
        when: AnimationCondition::ControllerGrounded { grounded: true },
        also: Vec::new(),
        blend_seconds: 0.0,
    });
    editor.apply_edit(EditCommand::SetAnimationGraph {
        id: id.clone(),
        graph,
    })?;
    let history = editor.session.undo_history().len();
    assert!(click(&mut editor, "Inline").is_none());
    assert!(click(&mut editor, "inspector-signal").is_none());
    let (_, output) = draw(&mut editor, Vec::new(), false);
    assert!(
        position(
            &output,
            "Controller conditions need a Character Controller for this visual."
        )
        .is_some()
    );
    assert!(click(&mut editor, "Apply bindings").is_none());
    assert_eq!(editor.session.undo_history().len(), history);
    assert!(click(&mut editor, "Choose…").is_none());
    draw(&mut editor, Vec::new(), false);
    let (edit, output) = draw(&mut editor, vec![egui::Event::Text("sweepx".into())], false);
    assert!(edit.is_none());
    assert!(position(&output, "No matching clips").is_some());
    let (_, output) = draw(
        &mut editor,
        vec![egui::Event::Key {
            key: egui::Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
        false,
    );
    assert!(position(&output, "No matching clips").is_none());
    assert!(click(&mut editor, "Wide Sweep").is_none());
    let Some(InspectorEdit::Apply(edit)) = click(&mut editor, "Apply bindings") else {
        panic!("expected one Inspector edit after mapping the shared clip slot");
    };
    match &edit {
        EditCommand::SetEntityProperty {
            property:
                EntityPropertyEdit::AnimationGraphBinding {
                    value: Some(binding),
                },
            ..
        } => {
            assert_eq!(binding.graph, id);
            assert_eq!(
                binding.clips,
                BTreeMap::from([("Signal".into(), "Wide Sweep".into())])
            );
        }
        _ => panic!("expected a shared graph binding edit"),
    }
    editor.apply_edit(edit)?;
    assert_eq!(editor.session.undo_history().len(), history + 1);
    editor.apply_edit(EditCommand::Undo {})?;
    assert!(
        editor
            .session
            .project()
            .animation_graphs()
            .contains_key(&id)
    );

    let controller: zeph_render::CharacterSettings = serde_json::from_value(serde_json::json!({
        "actor": "assembly",
        "motor": {"jump_enabled": false},
        "colliders": [],
        "locomotion": {
            "visual": ENTITY, "idle": "Wide Sweep", "walk": "Counter Signal", "jump": "Counter Signal"
        }
    }))?;
    editor.apply_edit(EditCommand::SetCharacter {
        scene: SCENE.into(),
        character: Some(Box::new(controller.clone())),
    })?;
    let history = editor.session.undo_history().len();
    let before = editor.session.manifest_json()?;
    let bad_clip = InitialClip {
        name: "Missing clip",
        looping: true,
    };
    assert!(
        editor
            .session
            .execute(EditCommand::SetEntityProperty {
                scene: SCENE.into(),
                entities: vec![ENTITY.into()],
                property: EntityPropertyEdit::ReplaceLocomotionWithAnimationStateMachine {
                    value: Box::new(bad_clip.machine()),
                },
            })
            .is_err()
    );
    assert_eq!(editor.session.manifest_json()?, before);
    assert_eq!(editor.session.undo_history().len(), history);
    let Some(InspectorEdit::Apply(edit)) = click(&mut editor, "Switch to Animation State Machine")
    else {
        panic!("expected an edit to switch from built-in Locomotion");
    };
    editor.apply_edit(edit)?;
    let machine = read_machine(&editor.session).expect("custom machine on the same visual");
    assert_eq!(machine.initial, "Idle");
    assert_eq!(
        machine
            .states
            .iter()
            .map(|state| (state.name.as_str(), state.clip.as_str(), state.looping))
            .collect::<Vec<_>>(),
        [
            ("Idle", "Wide Sweep", true),
            ("Walk", "Counter Signal", true)
        ],
    );
    assert_eq!(machine.transitions.len(), 3);
    assert_eq!(machine.transitions[0].from, "Idle");
    assert_eq!(machine.transitions[0].to, "Walk");
    assert_eq!(
        machine.transitions[0].when,
        AnimationCondition::ControllerSpeed {
            speed: zeph_render::AnimationControllerSpeed::Horizontal,
            comparison: zeph_render::AnimationSpeedComparison::Above,
            meters_per_second: 0.04,
        },
    );
    assert_eq!(
        machine.transitions[0].also,
        [AnimationCondition::ControllerGrounded { grounded: true }],
    );
    let airborne_fallback = &machine.transitions[2];
    assert_eq!(airborne_fallback.from, "Walk");
    assert_eq!(airborne_fallback.to, "Idle");
    assert_eq!(
        airborne_fallback.when,
        AnimationCondition::ControllerAirborneOutsideStep,
    );
    assert!(airborne_fallback.also.is_empty());
    let mut expected = controller.clone();
    expected.locomotion = None;
    expected.facing = Some(controller.resolved_facing());
    assert_eq!(
        editor
            .session
            .inspect_scene(SCENE)?
            .scene
            .entities()
            .unwrap()
            .character,
        Some(expected),
    );
    assert_eq!(editor.session.undo_history().len(), history + 1);
    let after = editor.session.manifest_json()?;
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(editor.session.manifest_json()?, before);
    editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(editor.session.manifest_json()?, after);
    editor.apply_edit(EditCommand::Undo {})?;
    let Some(InspectorEdit::Apply(edit)) = choose_animator(&mut editor) else {
        panic!("expected Add Component to convert Locomotion to an editable graph");
    };
    editor.apply_edit(edit)?;
    assert_eq!(editor.session.manifest_json()?, after);
    Ok(())
}

#[test]
fn locomotion_conversion_keeps_fall_independent_of_jump() -> Result<()> {
    let mut settings = zeph_render::LocomotionSettings {
        visual: ENTITY.into(),
        idle: "Rest".into(),
        walk: "March".into(),
        jump: Some("Lift".into()),
        fall: Some("Drop".into()),
        foot_placement: None,
    };
    for (jump_enabled, has_fall) in [(false, true), (true, true), (false, false), (true, false)] {
        settings.fall = has_fall.then(|| "Drop".into());
        let graph = super::locomotion::editable_graph(&settings, jump_enabled);
        graph.validate()?;
        assert!(graph.states.iter().all(|state| state.playback_speed == 1.0));
        assert_eq!(
            graph
                .states
                .iter()
                .find(|state| state.name == "Rise")
                .map(|state| (state.clip.as_str(), state.looping)),
            jump_enabled.then_some(("Lift", false)),
        );
        assert_eq!(
            graph
                .states
                .iter()
                .find(|state| state.name == "Fall")
                .map(|state| (state.clip.as_str(), state.looping)),
            has_fall.then_some(("Drop", true)),
        );
        let descent = graph
            .transitions
            .iter()
            .find(|edge| {
                edge.from == "Walk"
                    && edge.when == AnimationCondition::ControllerAirborneOutsideStep
            })
            .expect("an autostep-aware descent transition");
        assert_eq!(descent.to, if has_fall { "Fall" } else { "Idle" });
        if has_fall || jump_enabled {
            assert_eq!(
                descent.also,
                [AnimationCondition::ControllerSpeed {
                    speed: AnimationControllerSpeed::Vertical,
                    comparison: AnimationSpeedComparison::AtOrBelow,
                    meters_per_second: 0.0,
                }],
            );
            let ascent = graph
                .transitions
                .iter()
                .find(|edge| {
                    edge.from == "Walk"
                        && edge.when == AnimationCondition::ControllerGrounded { grounded: false }
                })
                .expect("an immediate ascent transition");
            assert_eq!(ascent.to, if jump_enabled { "Rise" } else { "Idle" });
            assert_eq!(
                ascent.also,
                [AnimationCondition::ControllerSpeed {
                    speed: AnimationControllerSpeed::Vertical,
                    comparison: AnimationSpeedComparison::Above,
                    meters_per_second: 0.0,
                }],
            );
        } else {
            assert!(descent.also.is_empty());
        }
    }
    Ok(())
}

#[test]
fn animation_graph_actions_are_visible_before_fields_and_validate_the_current_draft() {
    let context = egui::Context::default();
    context.all_styles_mut(|style| style.animation_time = 0.0);
    let input = ActionMap::default();
    let values = BTreeMap::new();
    let options = ConditionOptions {
        values: &values,
        input: &input,
        controller: Controller::Character(true),
    };
    let clips = [(0, "Rest loop"), (1, "Walk loop"), (2, "Drop loop")];
    let source = super::locomotion::editable_graph(
        &zeph_render::LocomotionSettings {
            visual: ENTITY.into(),
            idle: "Rest loop".into(),
            walk: "Walk loop".into(),
            jump: None,
            fall: Some("Drop loop".into()),
            foot_placement: None,
        },
        false,
    );
    let mut draft = MachineDraft::from(source.clone());
    let draw = |draft: &mut MachineDraft, events| {
        let mut result = None;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(260.0, 620.0),
                )),
                events,
                ..Default::default()
            },
            |ui| result = Some(controls(ui, draft, &source, &clips, &options)),
        );
        (result.unwrap(), output)
    };
    let click = |draft: &mut MachineDraft, pos| {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(
            draft,
            vec![egui::Event::PointerMoved(pos), button(true), button(false)],
        )
        .0
        .0
    };

    let (_, output) = draw(&mut draft, Vec::new());
    let apply = position(&output, "Apply state machine").expect("visible Apply control");
    let state = position(&output, "State name").expect("visible state field");
    assert!(apply.y < state.y);
    assert!(position(&output, "Crossfade").is_none());
    assert!(click(&mut draft, apply).is_none());

    draft.names[0] = "Standby".into();
    draw(&mut draft, Vec::new());
    draw(&mut draft, Vec::new());
    draft.names[0].clear();
    assert!(
        click(&mut draft, apply).is_none(),
        "must reject a stale Apply click"
    );
    let (_, output) = draw(&mut draft, Vec::new());
    let revert = position(&output, "Revert").expect("visible Revert control");
    assert!(click(&mut draft, revert).is_none());
    assert_eq!(draft.names[0], "Idle");

    draft.names[0] = "Standby".into();
    draw(&mut draft, Vec::new());
    draw(&mut draft, Vec::new());
    let Some(saved) = click(&mut draft, apply) else {
        panic!("valid draft should produce one animation machine edit");
    };
    assert_eq!(saved.initial, "Standby");
    assert_eq!(saved.transitions.len(), source.transitions.len());
    assert!(
        saved
            .transitions
            .iter()
            .all(|edge| edge.from != "Idle" && edge.to != "Idle")
    );
}

#[test]
fn animation_state_machine_draft_references_survive_invalid_and_valid_renames() -> Result<()> {
    let clips = [(0, "Wide Sweep"), (1, "Counter Signal")];
    let input = ActionMap::default();
    let mut values = BTreeMap::from([("signal".into(), GameplayValue::Integer(0))]);
    let mut draft = MachineDraft::new("Wide Sweep", true);
    draft.add_state(Some(&clips));
    draft.add_transition(AnimationTransition {
        from: "State 1".into(),
        to: "State 2".into(),
        when: AnimationCondition::Equals {
            variable: "signal".into(),
            value: GameplayValue::Integer(1),
        },
        also: Vec::new(),
        blend_seconds: 0.2,
    });

    draft.names[0] = draft.names[1].clone();
    assert!(
        draft
            .definition(&clips, &values, &input)
            .unwrap_err()
            .to_string()
            .contains("duplicate")
    );
    draft.names[0] = "Standby".into();
    draft.names[1] = "Transmit".into();
    let machine = draft.definition(&clips, &values, &input)?;
    assert_eq!(machine.initial, "Standby");
    assert_eq!(machine.transitions[0].from, "Standby");
    assert_eq!(machine.transitions[0].to, "Transmit");
    values.insert("signal".into(), GameplayValue::Toggle(false));
    assert!(
        draft
            .definition(&clips, &values, &input)
            .unwrap_err()
            .to_string()
            .contains("Toggle")
    );
    draft.remove_state(0);
    let machine = draft.definition(&clips, &values, &input)?;
    assert_eq!(machine.initial, "Transmit");
    assert!(machine.transitions.is_empty());
    Ok(())
}

#[test]
fn animation_state_machine_inspector_keeps_controller_conditions_without_a_controller() {
    let input = ActionMap::default();
    let values = BTreeMap::new();
    let mut options = ConditionOptions {
        values: &values,
        input: &input,
        controller: Controller::Character(true),
    };
    let speed = AnimationCondition::ControllerSpeed {
        speed: AnimationControllerSpeed::Vertical,
        comparison: AnimationSpeedComparison::AtOrBelow,
        meters_per_second: -0.5,
    };
    let mut transition = AnimationTransition {
        from: "Jump".into(),
        to: "Fall".into(),
        when: speed.clone(),
        also: Vec::new(),
        blend_seconds: 0.1,
    };
    let context = egui::Context::default();
    context.all_styles_mut(|style| style.animation_time = 0.0);
    let draw = |transition: &mut AnimationTransition, options: &ConditionOptions<'_>, events| {
        context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| options.show(ui, transition, false, &BTreeMap::new()),
        )
    };
    let click = |transition: &mut AnimationTransition, options: &ConditionOptions<'_>, label| {
        let output = draw(transition, options, Vec::new());
        let pos = position(&output, label).unwrap_or_else(|| panic!("missing {label:?}"));
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(
            transition,
            options,
            vec![egui::Event::PointerMoved(pos), button(true), button(false)],
        )
    };
    click(&mut transition, &options, "Add AND condition");
    assert_eq!(
        transition.also,
        [AnimationCondition::ControllerGrounded { grounded: true }]
    );

    options.controller = Controller::Character(false);
    let output = draw(&mut transition, &options, Vec::new());
    assert!(
        position(
            &output,
            "Controller conditions need a Character Controller for this visual."
        )
        .is_some()
    );
    assert_eq!(transition.when, speed);

    click(&mut transition, &options, "Remove condition");
    assert!(transition.also.is_empty());
    assert_eq!(transition.when, speed);

    options.controller = Controller::Character(true);
    click(&mut transition, &options, "Vertical speed");
    click(&mut transition, &options, "Controller airborne");
    assert_eq!(
        transition.when,
        AnimationCondition::ControllerGrounded { grounded: false },
    );
    click(&mut transition, &options, "Controller airborne");
    click(&mut transition, &options, "Airborne outside autostep");
    assert_eq!(
        transition.when,
        AnimationCondition::ControllerAirborneOutsideStep,
    );
    click(&mut transition, &options, "Airborne outside autostep");
    click(&mut transition, &options, "Movement direction");
    click(&mut transition, &options, "Forward");
    click(&mut transition, &options, "Backward left");
    assert_eq!(
        transition.when,
        AnimationCondition::ControllerDirection {
            direction: zeph_render::AnimationDirection::BackwardLeft,
        },
    );

    options.controller = Controller::TopDown2d(true);
    transition.when = options.pressed();
    click(&mut transition, &options, "Action pressed");
    let output = draw(&mut transition, &options, Vec::new());
    assert!(position(&output, "Movement speed").is_some());
    assert!(position(&output, "Controller grounded").is_none());
    assert!(position(&output, "Controller airborne").is_none());
    assert!(position(&output, "Airborne outside autostep").is_none());
    assert!(position(&output, "Vertical speed").is_none());
    assert!(position(&output, "Movement direction").is_none());
    click(&mut transition, &options, "Movement speed");
    assert_eq!(
        transition.when,
        AnimationCondition::ControllerSpeed {
            speed: AnimationControllerSpeed::Horizontal,
            comparison: AnimationSpeedComparison::Above,
            meters_per_second: 0.0,
        }
    );
}

fn read_machine(session: &EditSession) -> Option<AnimationStateMachine> {
    session
        .inspect_scene(SCENE)
        .ok()?
        .scene
        .entities()?
        .entities
        .iter()
        .find(|entity| entity.id == ENTITY)?
        .components
        .animation_state_machine()
        .cloned()
}

fn position(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
    fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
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
