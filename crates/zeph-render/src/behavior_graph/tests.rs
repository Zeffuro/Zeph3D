use super::*;
use crate::{BehaviorCondition, BehaviorState, BehaviorWrite, IntegerComparison};

fn graph_id() -> AssetId {
    AssetId::parse("behavior-graph/sentry").unwrap()
}

fn sentry() -> BehaviorStateMachine {
    serde_json::from_value(serde_json::json!({
        "initial": "Patrol",
        "states": [
            {"name": "Patrol"},
            {"name": "Alert", "on_enter": [{"variable": "reported", "value": true}]}
        ],
        "state_variable": "state",
        "transitions": [
            {
                "from": "Patrol",
                "to": "Alert",
                "when": {"type": "trigger", "entity": "recall-pad", "phase": "entered"},
                "also": [{"type": "equals", "variable": "reported", "value": false}]
            },
            {
                "from": "Alert",
                "to": "Patrol",
                "when": {"type": "after_ticks", "ticks": 30},
                "also": [
                    {"type": "trigger", "entity": "recall-pad", "phase": "exited"},
                    {"type": "trigger", "entity": "recall-pad", "phase": "exited"},
                    {"type": "equals", "variable": "state", "value": "Alert"}
                ]
            }
        ]
    }))
    .unwrap()
}

#[test]
fn shared_definition_resolves_each_instances_conditions_and_outputs() {
    let graph = sentry();
    let slots = BehaviorGraphSlots::of(&graph).unwrap();
    assert_eq!(
        slots.sensors["recall-pad"],
        [
            CharacterTriggerPhase::Entered,
            CharacterTriggerPhase::Exited
        ]
    );
    assert_eq!(
        slots.variables["state"],
        GameplayValue::Text("Patrol".into())
    );
    assert!(matches!(
        slots.variables["reported"],
        GameplayValue::Toggle(_)
    ));

    let identity = BehaviorGraphBinding::identity(graph_id(), &graph).unwrap();
    assert_eq!(identity.resolve(&graph).unwrap(), graph);
    for (actor, sensor) in [("west", "west/recall-pad"), ("east", "east/recall-pad")] {
        let binding = BehaviorGraphBinding {
            graph: graph_id(),
            sensors: [("recall-pad".into(), sensor.into())].into(),
            variables: [
                ("state".into(), format!("game/{actor}-state")),
                ("reported".into(), format!("{actor}-reported")),
            ]
            .into(),
        };
        let encoded = serde_json::to_string(&binding).unwrap();
        let decoded: BehaviorGraphBinding = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, binding);
        let resolved = decoded.resolve(&graph).unwrap();
        assert_eq!(resolved.initial, graph.initial);
        assert_eq!(resolved.state_variable, Some(format!("game/{actor}-state")));
        assert_eq!(
            resolved.states[1].on_enter[0].variable,
            format!("{actor}-reported")
        );
        assert_eq!(
            resolved.trigger_references().collect::<Vec<_>>(),
            [
                (sensor, CharacterTriggerPhase::Entered),
                (sensor, CharacterTriggerPhase::Exited),
                (sensor, CharacterTriggerPhase::Exited),
            ]
        );
        assert_eq!(
            resolved.transitions[0].also[0],
            BehaviorCondition::Equals {
                variable: format!("{actor}-reported"),
                value: GameplayValue::Toggle(false),
            }
        );
        assert_eq!(resolved.transitions[1].when, graph.transitions[1].when);
        assert_eq!(
            resolved.transitions[1].also[2],
            BehaviorCondition::Equals {
                variable: format!("game/{actor}-state"),
                value: GameplayValue::Text("Alert".into()),
            }
        );
    }
}

#[test]
fn behavior_integer_comparison_resolves_an_integer_slot() -> Result<()> {
    let mut graph = sentry();
    graph.transitions[0]
        .also
        .push(BehaviorCondition::CompareInteger {
            variable: "score".into(),
            comparison: IntegerComparison::AtLeast,
            value: 2,
        });
    let slots = BehaviorGraphSlots::of(&graph)?;
    assert_eq!(slots.variables["score"], GameplayValue::Integer(2));

    let mut binding = BehaviorGraphBinding::identity(graph_id(), &graph)?;
    binding
        .variables
        .insert("score".into(), "game/total".into());
    let resolved = binding.resolve(&graph)?;
    assert_eq!(
        resolved.transitions[0].also[1],
        BehaviorCondition::CompareInteger {
            variable: "game/total".into(),
            comparison: IntegerComparison::AtLeast,
            value: 2,
        }
    );
    assert!(resolved.reads_or_writes("game/total"));
    resolved.validate_game_defaults(&[("total".into(), GameplayValue::Integer(0))].into())?;
    assert!(
        resolved
            .validate_game_defaults(&[("total".into(), GameplayValue::Toggle(false))].into(),)
            .is_err()
    );

    binding.variables.insert("score".into(), "reported".into());
    assert!(binding.resolve(&graph).is_err());
    Ok(())
}

#[test]
fn binding_requires_exact_slot_coverage_and_valid_references() {
    let graph = sentry();
    let identity = BehaviorGraphBinding::identity(graph_id(), &graph).unwrap();
    let mut binding = identity.clone();
    binding.sensors.clear();
    assert!(
        binding
            .resolve(&graph)
            .unwrap_err()
            .to_string()
            .contains("unmapped gameplay graph sensor slot")
    );
    let mut binding = identity.clone();
    binding.variables.remove("reported");
    assert!(
        binding
            .resolve(&graph)
            .unwrap_err()
            .to_string()
            .contains("unmapped gameplay graph variable slot")
    );
    let mut binding = identity.clone();
    binding.variables.insert("extra".into(), "extra".into());
    assert!(
        binding
            .resolve(&graph)
            .unwrap_err()
            .to_string()
            .contains("unknown gameplay graph variable slot")
    );
    let mut binding = identity.clone();
    binding.sensors.insert("extra".into(), "extra".into());
    assert!(
        binding
            .resolve(&graph)
            .unwrap_err()
            .to_string()
            .contains("unknown gameplay graph sensor slot")
    );

    for (slot, target) in [("../pad", "pad"), ("pad", "actor//pad")] {
        let binding = BehaviorGraphBinding {
            sensors: [(slot.into(), target.into())].into(),
            ..identity.clone()
        };
        assert!(binding.validate().is_err());
    }
    for (slot, target) in [("game/", "state"), ("state", "actor/state")] {
        let binding = BehaviorGraphBinding {
            variables: [(slot.into(), target.into())].into(),
            ..identity.clone()
        };
        assert!(binding.validate().is_err());
    }
    let binding = BehaviorGraphBinding {
        graph: AssetId::parse("animation-graph/sentry").unwrap(),
        ..identity
    };
    assert!(
        binding
            .validate()
            .unwrap_err()
            .to_string()
            .contains("behavior-graph/")
    );
}

#[test]
fn graph_rejects_mixed_variable_kinds_and_conflicting_aliases() {
    let mut graph = sentry();
    graph.states[1].on_enter[0].value = GameplayValue::Integer(1);
    assert!(
        BehaviorGraphSlots::of(&graph)
            .unwrap_err()
            .to_string()
            .contains("Toggle")
    );

    let mut graph = sentry();
    let BehaviorCondition::Equals { value, .. } = &mut graph.transitions[1].also[2] else {
        unreachable!();
    };
    *value = GameplayValue::Toggle(true);
    assert!(
        BehaviorGraphSlots::of(&graph)
            .unwrap_err()
            .to_string()
            .contains("Text")
    );

    let mut graph = sentry();
    graph.states[1].on_enter.push(BehaviorWrite {
        variable: "ready".into(),
        value: GameplayValue::Toggle(true),
    });
    let mut identity = BehaviorGraphBinding::identity(graph_id(), &graph).unwrap();
    identity.variables.insert("ready".into(), "reported".into());
    assert!(
        identity
            .resolve(&graph)
            .unwrap_err()
            .to_string()
            .contains("duplicate state write")
    );

    let graph = BehaviorStateMachine {
        state_variable: None,
        states: vec![
            BehaviorState {
                on_enter: vec![BehaviorWrite {
                    variable: "counter".into(),
                    value: GameplayValue::Integer(0),
                }],
                ..graph.states[0].clone()
            },
            graph.states[1].clone(),
        ],
        ..graph
    };
    let mut binding = BehaviorGraphBinding::identity(graph_id(), &graph).unwrap();
    binding.variables.insert("counter".into(), "ready".into());
    let error = binding.resolve(&graph).unwrap_err().to_string();
    assert!(
        error.contains("operand for \"ready\" must be Toggle"),
        "{error}"
    );
}

#[test]
fn binding_deserialization_rejects_duplicate_mapping_keys() {
    for field in ["sensors", "variables"] {
        let json = format!(
            r#"{{"graph":"behavior-graph/sentry","{field}":{{"slot":"first","slot":"second"}}}}"#
        );
        let error = serde_json::from_str::<BehaviorGraphBinding>(&json).unwrap_err();
        assert!(error.to_string().contains("duplicate key"), "{error}");
    }
    let binding =
        serde_json::from_str::<BehaviorGraphBinding>(r#"{"graph":"behavior-graph/no-slots"}"#)
            .unwrap();
    let graph = BehaviorStateMachine::default();
    assert_eq!(binding.resolve(&graph).unwrap(), graph);
}
