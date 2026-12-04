use std::path::Path;

use serde_json::json;

use crate::{AnimationCondition, AnimationState, AnimationTransition, GameplayValue};

use super::{super::EditSession, *};

#[test]
fn shared_graph_edits_are_atomic_across_bindings_and_history() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let manifest = json!({
        "version": 1, "title": "Signal pair", "default_scene": "main",
        "game_variables": {"right": false},
        "scenes": [{
            "id": "main", "title": "Main", "background": [0.02, 0.04, 0.06],
            "geometry": {
                "type": "entities", "gameplay_values": {"left": false},
                "entities": [
                    {"id": "west", "name": "West", "visual": {"type": "skinned", "asset": "anim/gltf-signal-arm"}},
                    {"id": "east", "name": "East", "visual": {"type": "skinned", "asset": "anim/textured-signal-arm"}}
                ]
            }
        }]
    });
    let mut session = EditSession::new(Project::read_with_assets(
        &root,
        serde_json::to_vec(&manifest)?.as_slice(),
    )?);
    let edit_entity = |entity: &str, property| EditCommand::SetEntityProperty {
        scene: "main".into(),
        entities: vec![entity.to_owned()],
        property,
    };
    let graph = AnimationStateMachine {
        initial: "Watch".into(),
        inputs: Default::default(),
        states: vec![
            AnimationState {
                name: "Watch".into(),
                clip: "Wide Sweep".into(),
                looping: true,
                playback_speed: 1.0,
            },
            AnimationState {
                name: "Signal".into(),
                clip: "Counter Signal".into(),
                looping: false,
                playback_speed: 1.0,
            },
        ],
        transitions: vec![AnimationTransition {
            from: "Watch".into(),
            to: "Signal".into(),
            when: AnimationCondition::Equals {
                variable: "left".into(),
                value: GameplayValue::Toggle(true),
            },
            also: Vec::new(),
            blend_seconds: 0.12,
        }],
    };
    let id = AssetId::parse("animation-graph/signal")?;
    let set = |graph| EditCommand::SetAnimationGraph {
        id: id.clone(),
        graph,
    };
    let share = || EditCommand::ShareAnimationStateMachine {
        scene: "main".into(),
        entity: "west".into(),
        id: id.clone(),
    };
    session.execute(edit_entity(
        "west",
        EntityPropertyEdit::AnimationStateMachine {
            value: Some(Box::new(graph.clone())),
        },
    ))?;
    let inline = session.manifest_json()?;
    let undo = session.undo_history().len();
    assert!(session.execute_for_scene(share(), "main")?.entities);
    assert_eq!(session.undo_history().len(), undo + 1);
    let shared = session.manifest_json()?;
    assert!(session.execute(share()).is_err());
    assert_eq!(session.manifest_json()?, shared);
    assert!(
        session
            .execute_for_scene(EditCommand::Undo {}, "main")?
            .entities
    );
    assert_eq!(session.manifest_json()?, inline);
    assert!(
        session
            .execute_for_scene(EditCommand::Redo {}, "main")?
            .entities
    );
    assert_eq!(session.manifest_json()?, shared);

    let mut binding = AnimationGraphBinding {
        graph: id.clone(),
        clips: BTreeMap::from([
            ("Wide Sweep".into(), "Counter Signal".into()),
            ("Counter Signal".into(), "Wide Sweep".into()),
        ]),
        variables: BTreeMap::from([("left".into(), "game/right".into())]),
    };
    let bind = |binding| {
        edit_entity(
            "east",
            EntityPropertyEdit::AnimationGraphBinding {
                value: Some(Box::new(binding)),
            },
        )
    };
    binding.clips.remove("Counter Signal");
    assert!(session.execute(bind(binding.clone())).is_err());
    assert_eq!(session.manifest_json()?, shared);
    binding
        .clips
        .insert("Counter Signal".into(), "Wide Sweep".into());
    session.execute(bind(binding))?;
    let both = session.manifest_json()?;
    let two_bindings = session.undo_history().len();
    assert!(
        !session
            .execute_for_scene(set(graph.clone()), "main")?
            .entities
    );
    assert_eq!(session.undo_history().len(), two_bindings);
    let mut missing_slot = graph.clone();
    missing_slot.states[1].clip = "Unbound".into();
    assert!(session.execute(set(missing_slot)).is_err());
    assert!(
        session
            .execute(EditCommand::SetGameVariable {
                name: "right".into(),
                value: None
            })
            .is_err()
    );
    assert!(
        session
            .execute(EditCommand::SetGameplayValue {
                scene: "main".into(),
                name: "left".into(),
                value: None
            })
            .is_err()
    );
    assert_eq!(session.manifest_json()?, both);
    assert_eq!(session.undo_history().len(), two_bindings);

    let mut changed = graph;
    changed.initial = "Signal".into();
    assert!(session.execute_for_scene(set(changed), "main")?.entities);
    let saved = session.manifest_json()?;
    let reopened = Project::read_with_assets(&root, saved.as_slice())?;
    let scene = reopened.scenes[0].entities().expect("authored scene");
    assert_eq!(reopened.animation_graphs().len(), 1);
    for (entity, clip, variable) in [
        (&scene.entities[0], "Wide Sweep", "left"),
        (&scene.entities[1], "Counter Signal", "game/right"),
    ] {
        let effective = reopened
            .animation_machine(entity)?
            .context("linked animation")?;
        assert_eq!(effective.initial, "Signal");
        assert_eq!(effective.states[0].clip, clip);
        assert_eq!(effective.value_references().next().unwrap().0, variable);
    }
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, both);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, saved);
    Ok(())
}
