use serde_json::json;

use crate::{
    EntityScene, SceneRenderer,
    components::{
        BOX_COLLIDER_3D_ID, CHARACTER_BODY_2D_ID, CHARACTER_MOTOR_3D_ID, CIRCLE_COLLIDER_2D_ID,
        ComponentValue, LUAU_SCRIPT_ID, TOP_DOWN_MOVEMENT_ID,
    },
    editing::{EditCommand, EditSession, EntityPropertyEdit},
};

use super::*;

#[test]
fn gameplay_state_machine_rejects_invalid_typed_edits_without_changing_history() -> Result<()> {
    let manifest = br#"{
        "version":1,"title":"Behavior","default_scene":"lab",
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","gameplay_values":{"status":"Idle","seen":false},
            "entities":[{"id":"actor","name":"Actor"}]
        }}]
    }"#;
    let mut session = EditSession::read_manifest(manifest.as_slice())?;
    let edit = |machine: BehaviorStateMachine| EditCommand::SetEntityProperty {
        scene: "lab".into(),
        entities: vec!["actor".into()],
        property: EntityPropertyEdit::BehaviorStateMachine {
            value: Some(Box::new(machine)),
        },
    };
    let machine = BehaviorStateMachine {
        state_variable: Some("status".into()),
        ..Default::default()
    };
    session.execute(edit(machine.clone()))?;
    let revision = session.revision();
    let saved = session.manifest_json()?;

    let mut invalid = machine;
    invalid.states[0].on_enter.push(BehaviorWrite {
        variable: "seen".into(),
        value: GameplayValue::Text("bad type".into()),
    });
    assert!(
        format!("{:#}", session.execute(edit(invalid)).unwrap_err()).contains("must be Toggle")
    );
    let remove = EditCommand::SetGameplayValue {
        scene: "lab".into(),
        name: "status".into(),
        value: None,
    };
    assert!(
        format!("{:#}", session.execute(remove).unwrap_err())
            .contains("Disconnect gameplay variable")
    );
    assert_eq!(session.revision(), revision);
    assert_eq!(session.manifest_json()?, saved);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(
        session.project().scenes[0]
            .entities()
            .unwrap()
            .behavior_machines()
            .count(),
        0
    );
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, saved);
    Ok(())
}

#[test]
fn gameplay_state_machine_prefab_remaps_each_trigger_to_its_own_instance() -> Result<()> {
    let manifest = json!({
        "version":1,"title":"Behavior","default_scene":"lab",
        "prefabs":{"gate":{"version":1,"entities":[
            {"id":"sensor","name":"Sensor","components":[{"type":"zeph/box-collider-2d","version":1,"fields":{"sensor":true}}]},
            {"id":"rule","name":"Rule","components":[{"type":"zeph/behavior-state-machine","version":1,"fields":{
                "initial":"Waiting","states":[{"name":"Waiting"},{"name":"Visited"}],
                "transitions":[{"from":"Waiting","to":"Visited","when":{"type":"trigger","entity":"sensor","phase":"entered"}}]
            }}]}
        ]}},
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"projection":"orthographic","geometry":{
            "type":"entities","entities":[{"id":"west","name":"West"},{"id":"east","name":"East"}],
            "prefab_instances":[{"anchor":"west","prefab":"gate"},{"anchor":"east","prefab":"gate"}]
        }}]
    });
    let bytes = serde_json::to_vec(&manifest)?;
    let session = EditSession::read_manifest(bytes.as_slice())?;
    let scene = session.project().scenes[0].entities().unwrap();
    let targets: BTreeSet<_> = scene
        .behavior_machines()
        .map(|(id, machine)| {
            let [(target, phase)] = machine
                .trigger_references()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            assert_eq!(
                scene.prefab_member(id).unwrap().anchor,
                scene.prefab_member(target).unwrap().anchor
            );
            assert!(scene.behavior_trigger_available(target, phase));
            target
        })
        .collect();
    assert_eq!(targets.len(), 2);
    SceneRenderer::new(session.project(), 0)?;
    let saved = session.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    assert_eq!(reopened.project().scenes[0].entities(), Some(scene));
    Ok(())
}

#[test]
fn gameplay_state_machine_motor_direction_and_motion_ownership() -> Result<()> {
    let fields = json!({
        "initial": "Wait",
        "states": [
            {"name": "Wait"},
            {"name": "Walk", "motion": {"type": "motor2d", "direction": [-0.5, 0.5]}}
        ]
    });
    let mut machine: BehaviorStateMachine = serde_json::from_value(fields.clone())?;
    assert_eq!(serde_json::to_value(&machine)?, fields);
    machine.validate()?;
    assert!(machine.uses_motor_2d());
    assert!(!machine.owns_motion());

    for direction in [[0.0, 0.0], [1.0, 0.0], [0.6, 0.8]] {
        machine.states[1].motion = BehaviorMotion::Motor2d { direction };
        machine.validate()?;
    }
    for direction in [[1.0, 1.0], [f32::NAN, 0.0], [0.0, f32::INFINITY]] {
        machine.states[1].motion = BehaviorMotion::Motor2d { direction };
        assert!(
            machine
                .validate()
                .unwrap_err()
                .to_string()
                .contains("direction must be finite and have length at most 1")
        );
    }
    machine.states[1].motion = BehaviorMotion::Motor2d {
        direction: [1.0, 0.0],
    };
    for motion in [
        BehaviorMotion::MoveTo {
            offset: [1.0, 0.0, 0.0],
            speed: 1.0,
        },
        BehaviorMotion::PingPong {
            offset: [1.0, 0.0, 0.0],
            speed: 1.0,
        },
    ] {
        machine.states[0].motion = motion;
        assert!(
            machine
                .validate()
                .unwrap_err()
                .to_string()
                .contains("cannot combine 2D motor motion and visual offsets")
        );
    }
    Ok(())
}

#[test]
fn gameplay_state_machine_motor_prefab_requires_its_own_operational_body() -> Result<()> {
    let manifest = json!({
        "version":1,"title":"Behavior","default_scene":"lab",
        "prefabs":{"sentry":{"version":1,"entities":[
            {"id":"actor","name":"Sentry","components":[
                {"type":CHARACTER_BODY_2D_ID,"version":1},
                {"type":CIRCLE_COLLIDER_2D_ID,"version":1},
                {"type":TOP_DOWN_MOVEMENT_ID,"version":1},
                {"type":"zeph/behavior-state-machine","version":1,"fields":{
                    "initial":"Patrol","states":[{"name":"Patrol","motion":{"type":"motor2d","direction":[1,0]}}]
                }}
            ]}
        ]}},
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"projection":"orthographic","geometry":{
            "type":"entities","entities":[{"id":"west","name":"West"},{"id":"east","name":"East"}],
            "prefab_instances":[{"anchor":"west","prefab":"sentry"},{"anchor":"east","prefab":"sentry"}]
        }}]
    });
    let bytes = serde_json::to_vec(&manifest)?;
    let mut session = EditSession::read_manifest(bytes.as_slice())?;
    let scene = session.project().scenes[0].entities().unwrap();
    let actors: BTreeMap<_, _> = scene
        .behavior_machines()
        .map(|(id, machine)| {
            assert!(machine.uses_motor_2d());
            (scene.prefab_member(id).unwrap().anchor.as_str(), id)
        })
        .collect();
    assert_eq!(actors.len(), 2);
    let west = actors["west"].to_owned();
    let saved = session.manifest_json()?;
    let reopened = EditSession::read_manifest(saved.as_slice())?;
    assert_eq!(reopened.project().scenes[0].entities(), Some(scene));

    let revision = session.revision();
    let unset = [
        CHARACTER_BODY_2D_ID,
        CIRCLE_COLLIDER_2D_ID,
        TOP_DOWN_MOVEMENT_ID,
    ]
    .map(|component| EntityPropertyEdit::ComponentPresence {
        component: component.into(),
        present: false,
    });
    let update = [
        (CHARACTER_BODY_2D_ID, "enabled", false),
        (CIRCLE_COLLIDER_2D_ID, "sensor", true),
    ]
    .map(
        |(component, property, value)| EntityPropertyEdit::Component {
            component: component.into(),
            property: property.into(),
            value: Some(ComponentValue::Bool(value)),
        },
    );
    for property in unset.into_iter().chain(update) {
        let error = session
            .execute(EditCommand::SetEntityProperty {
                scene: "lab".into(),
                entities: vec![west.clone()],
                property,
            })
            .unwrap_err();
        assert!(
            format!("{error:#}").contains("requires an enabled Character Body 2D"),
            "{error:#}"
        );
        assert_eq!(session.revision(), revision);
        assert_eq!(session.manifest_json()?, saved);
    }
    Ok(())
}

#[test]
fn gameplay_state_machine_motor_actions_are_optional_and_validate_the_owner() -> Result<()> {
    let fields = json!({
        "initial":"Rest",
        "states":[{"name":"Rest"},{"name":"Vault","motor_action_on_enter":"jump"}]
    });
    let mut machine: BehaviorStateMachine = serde_json::from_value(fields.clone())?;
    assert_eq!(serde_json::to_value(&machine)?, fields);
    assert!(machine.uses_motor_action());
    assert!(!machine.uses_motor_3d());
    assert!(machine.states[0].motor_action_on_enter.is_none());
    machine.validate()?;
    machine.states[0].motion = BehaviorMotion::Motor2d {
        direction: [0.0, 1.0],
    };
    assert!(
        machine
            .validate()
            .unwrap_err()
            .to_string()
            .contains("with 2D motor")
    );
    machine.states[0].motion = BehaviorMotion::Hold;

    let manifest = json!({"version":1,"title":"Motor actions","default_scene":"lab",
    "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
        "type":"entities","entities":[{"id":"door","name":"Door"},
            {"id":"mover","name":"Mover","components":[{"type":CHARACTER_MOTOR_3D_ID,"version":1}]}]
    }}]});
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let before = session.manifest_json()?;
    let attach = |entity: &str| EditCommand::SetEntityProperty {
        scene: "lab".into(),
        entities: vec![entity.into()],
        property: EntityPropertyEdit::BehaviorStateMachine {
            value: Some(Box::new(machine.clone())),
        },
    };
    let error = session.execute(attach("door")).unwrap_err();
    assert!(format!("{error:#}").contains("motor action on \"door\""));
    assert_eq!(session.manifest_json()?, before);
    session.execute(attach("mover"))?;
    let authored = session.manifest_json()?;
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, before);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, authored);
    let reopened = EditSession::read_manifest(authored.as_slice())?;
    let [(_, stored)] = reopened.project().scenes[0]
        .entities()
        .unwrap()
        .behavior_machines()
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    assert_eq!(stored, &machine);
    Ok(())
}

#[test]
fn gameplay_state_machine_3d_motor_directions_and_ownership_round_trip() -> Result<()> {
    let fields = json!({
        "initial":"Wait",
        "states":[{"name":"Wait"},{"name":"Patrol","motion":{"type":"motor3d","direction":[-0.5,0.75]}}]
    });
    let mut machine: BehaviorStateMachine = serde_json::from_value(fields.clone())?;
    assert_eq!(serde_json::to_value(&machine)?, fields);
    machine.validate()?;
    assert!(machine.uses_motor_3d());
    assert!(!machine.uses_motor_2d());
    assert!(!machine.owns_motion());
    for direction in [[1.0, 1.0], [f32::NAN, 0.0], [0.0, f32::INFINITY]] {
        machine.states[0].motion = BehaviorMotion::Motor3d { direction };
        assert!(
            machine
                .validate()
                .unwrap_err()
                .to_string()
                .contains("direction must be finite")
        );
    }
    machine.states[0].motion = BehaviorMotion::Motor2d {
        direction: [0.0, 1.0],
    };
    assert!(
        machine
            .validate()
            .unwrap_err()
            .to_string()
            .contains("combine 2D and 3D")
    );
    machine.states[0].motion = BehaviorMotion::MoveTo {
        offset: [1.0, 0.0, 0.0],
        speed: 1.0,
    };
    assert!(
        machine
            .validate()
            .unwrap_err()
            .to_string()
            .contains("combine 3D motor motion and visual offsets")
    );
    Ok(())
}

#[test]
fn gameplay_state_machine_3d_prefab_keeps_validated_capsule_edits() -> Result<()> {
    let manifest = json!({
        "version":1,"title":"Behavior","default_scene":"lab",
        "prefabs":{"sentry":{"version":1,"entities":[
            {"id":"actor","name":"Sentry","components":[
                {"type":CHARACTER_MOTOR_3D_ID,"version":1,"fields":{"feet_offset":-0.3}},
                {"type":"zeph/behavior-state-machine","version":1,"fields":{
                    "initial":"Patrol","states":[{"name":"Patrol","motion":{"type":"motor3d","direction":[0,1]}}]
                }}
            ]}
        ]}},
        "scenes":[{"id":"lab","title":"Lab","background":[0,0,0],"geometry":{
            "type":"entities","entities":[{"id":"west","name":"West"},{"id":"east","name":"East"}],
            "prefab_instances":[{"anchor":"west","prefab":"sentry"},{"anchor":"east","prefab":"sentry"}]
        }}]
    });
    let bytes = serde_json::to_vec(&manifest)?;
    let mut session = EditSession::read_manifest(bytes.as_slice())?;
    let scene = session.project().scenes[0].entities().unwrap();
    let actors: BTreeMap<_, _> = scene
        .behavior_machines()
        .map(|(id, machine)| {
            assert!(machine.uses_motor_3d());
            (scene.prefab_member(id).unwrap().anchor.as_str(), id)
        })
        .collect();
    assert_eq!(actors.len(), 2);
    let west = actors["west"].to_owned();
    let east = actors["east"].to_owned();
    let fields = |radius| EntityPropertyEdit::Component {
        component: CHARACTER_MOTOR_3D_ID.into(),
        property: "radius".into(),
        value: Some(ComponentValue::Number(radius)),
    };
    let edit = |property| EditCommand::SetEntityProperty {
        scene: "lab".into(),
        entities: vec![west.clone()],
        property,
    };
    let initial = session.manifest_json()?;
    let revision = session.revision();
    for (property, expected) in [
        (fields(0.9), "height must be at least twice the radius"),
        (fields(0.01), "radius must exceed skin"),
        (
            EntityPropertyEdit::ComponentPresence {
                component: CHARACTER_MOTOR_3D_ID.into(),
                present: false,
            },
            "requires Character Motor 3D on the same entity",
        ),
    ] {
        let error = session.execute(edit(property)).unwrap_err();
        assert!(format!("{error:#}").contains(expected), "{error:#}");
        assert_eq!(session.revision(), revision);
        assert_eq!(session.manifest_json()?, initial);
    }
    session.execute(edit(fields(0.4)))?;
    let updated = session.manifest_json()?;
    let reopened = EditSession::read_manifest(updated.as_slice())?;
    let scene = reopened.project().scenes[0].entities().unwrap();
    for (id, radius) in [(west.as_str(), 0.4), (east.as_str(), 0.35)] {
        let actor = scene
            .entities
            .iter()
            .find(|entity| entity.id == id)
            .unwrap();
        let settings = actor.components.character_motor_3d().unwrap();
        assert_eq!(settings.motor.radius, radius);
        assert_eq!(settings.feet_offset, -0.3);
        assert!(!settings.motor.jump_enabled);
        assert!(!settings.face_movement);
    }
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, updated);
    Ok(())
}

#[test]
fn gameplay_state_machine_3d_motor_rejects_moving_hierarchies_and_duplicate_ownership() -> Result<()>
{
    let motor = json!({"type":CHARACTER_MOTOR_3D_ID,"version":1});
    let collider = json!({"type":BOX_COLLIDER_3D_ID,"version":1});
    let visual_motion = json!({
        "type":"zeph/behavior-state-machine","version":1,"fields":{
            "initial":"Patrol",
            "states":[{"name":"Patrol","motion":{"type":"move_to","offset":[1,0,0],"speed":1}}]
        }
    });
    let mut authored = json!({"entities":[
        {"id":"anchor","name":"Anchor"},
        {"id":"sentry","name":"Sentry","parent":"anchor","components":[motor]},
        {"id":"box","name":"Box","components":[collider]}
    ]});
    let validate = |value| serde_json::from_value::<EntityScene>(value)?.validate_structure();
    validate(authored.clone())?;
    let mut candidate = authored.clone();
    candidate["entities"][0]["components"] = json!([visual_motion]);
    assert!(format!("{:#}", validate(candidate).unwrap_err()).contains("requires fixed ancestors"));
    let mut candidate = authored.clone();
    candidate["entities"][0]["components"] = json!([motor]);
    assert!(format!("{:#}", validate(candidate).unwrap_err()).contains("requires fixed ancestors"));
    let mut candidate = authored.clone();
    candidate["entities"][2]["parent"] = json!("sentry");
    assert!(format!("{:#}", validate(candidate).unwrap_err()).contains("requires fixed ancestors"));
    let mut candidate = authored.clone();
    candidate["entities"][2]["parent"] = json!("anchor");
    validate(candidate.clone())?;
    candidate["entities"][2]["transform"]["scale"] = json!([1, 0, 1]);
    assert!(format!("{:#}", validate(candidate).unwrap_err()).contains("nonzero scale"));

    authored["entities"][1]
        .as_object_mut()
        .unwrap()
        .remove("parent");
    let mut candidate = authored.clone();
    candidate["character"] = json!({"actor":"sentry","colliders":[]});
    assert!(
        format!("{:#}", validate(candidate).unwrap_err())
            .contains("without another movement driver")
    );
    let mut candidate = authored.clone();
    candidate["character"] = json!({"actor":"anchor","colliders":[{"entity":"box"}]});
    assert!(
        format!("{:#}", validate(candidate).unwrap_err())
            .contains("already has a collider assigned")
    );
    let mut candidate = authored.clone();
    candidate["entities"][1]["components"] = json!([motor, collider]);
    assert!(
        format!("{:#}", validate(candidate).unwrap_err())
            .contains("cannot combine Character Motor 3D and Box Collider 3D")
    );
    let mut candidate = authored.clone();
    candidate["entities"][1]["components"] =
        json!([motor,{"type":CHARACTER_BODY_2D_ID,"version":1}]);
    assert!(
        format!("{:#}", validate(candidate).unwrap_err())
            .contains("cannot combine 2D and 3D physics")
    );
    authored["entities"][1]["components"] = json!([motor,{
        "type":LUAU_SCRIPT_ID,"version":1,"fields":{"source":"script/test"}
    }]);
    assert!(
        format!("{:#}", validate(authored).unwrap_err())
            .contains("without another movement driver")
    );
    Ok(())
}

#[test]
fn gameplay_state_machine_3d_facing_validates_parent_scale() -> Result<()> {
    let mut scene: EntityScene = serde_json::from_value(json!({"entities":[
        {"id":"anchor","name":"Anchor","transform":{"rotation_degrees":[0,60,0],"scale":[2,2,2]}},
        {"id":"sentry","name":"Sentry","parent":"anchor","components":[
            {"type":CHARACTER_MOTOR_3D_ID,"version":1,"fields":{"face_movement":true}}
        ]}
    ]}))?;
    scene.validate_structure()?;
    for scale in [[2.0, 3.0, 2.0], [-2.0, 2.0, 2.0]] {
        scene.entities[0].transform.scale = scale;
        let error = scene.validate_structure().unwrap_err();
        assert!(format!("{error:#}").contains("face movement requires an unreflected parent"));
    }
    scene.entities[1]
        .components
        .set_field(CHARACTER_MOTOR_3D_ID, "face_movement", None)?;
    scene.validate_structure()
}
