use super::*;
use crate::{
    GameplayValue,
    components::BOX_COLLIDER_3D_ID,
    editing::{EditCommand, EditSession, EntityPropertyEdit},
};

fn trigger_geometry() -> Value {
    json!({
        "type":"entities",
        "gameplay_values":{"score":0,"exits":0,"seen":false},
        "entities":[
            {"id":"floor","name":"Floor","transform":{"translation":[0,-0.25,0],"scale":[10,0.25,4]},
             "components":[{"type":"zeph/box-collider-3d","version":1}]},
            {"id":"actor","name":"Actor","transform":{"translation":[0,0.02,0]},
             "components":[
                 {"type":"zeph/character-motor-3d","version":1,"fields":{"speed":3}},
                 {"type":"zeph/behavior-state-machine","version":1,"fields":{
                    "initial":"Walk","states":[{"name":"Walk","motion":{"type":"motor3d","direction":[1,0]}}]
                 }}
             ]},
            {"id":"anchor","name":"Anchor","transform":{"translation":[1.5,0,1.5],"rotation_degrees":[0,90,0],"scale":[2,2,2]}},
            {"id":"gate","name":"Gate","parent":"anchor","transform":{"translation":[0.75,0.4,0],"scale":[0.35,0.4,0.14]},
             "components":[{"type":"zeph/box-trigger-3d","version":1,"fields":{"connections":[
                 {"event":"entered","variable":"score","action":{"type":"add_integer","amount":1},"once":true},
                 {"event":"exited","variable":"exits","action":{"type":"add_integer","amount":1}}
             ]}}]},
            {"id":"muted","name":"Muted","parent":"anchor","transform":{"translation":[0.75,0.4,0],"scale":[0.35,0.4,0.14]},
             "components":[{"type":"zeph/box-trigger-3d","version":1,"fields":{"membership":[],"connections":[
                 {"event":"entered","variable":"score","action":{"type":"add_integer","amount":10}}
             ]}}]},
            {"id":"observer","name":"Observer","components":[{"type":"zeph/behavior-state-machine","version":1,"fields":{
                "initial":"Wait","states":[{"name":"Wait"},{"name":"Seen","on_enter":[
                    {"variable":"seen","value":true}
                ]}],
                "transitions":[{"from":"Wait","to":"Seen","when":{"type":"trigger","entity":"gate","phase":"entered"}}]
            }}]}
        ]
    })
}

#[test]
fn hierarchy_box_trigger_edges_drive_standalone_motor_gameplay_through_parent_transform()
-> Result<()> {
    let project = project(
        trigger_geometry(),
        json!({"named_actions":[],"bindings":[]}),
    )?;
    for _ in 0..2 {
        let mut scene = SceneRenderer::new(&project, 0)?;
        let mut input = Router::new(project.input_map())?;
        advance(&mut scene, &mut input, 0..60)?;
        let values = scene.gameplay_values().unwrap();
        assert_eq!(values["score"], GameplayValue::Integer(1));
        assert_eq!(values["exits"], GameplayValue::Integer(1));
        assert_eq!(values["seen"], GameplayValue::Toggle(true));
        let actors = scene.spatial_motor_snapshots().unwrap();
        assert!(actors[0].grounded && actors[0].feet[0] > 2.85, "{actors:?}");
    }
    Ok(())
}

#[test]
fn hierarchy_box_trigger_edits_validate_layers_and_keep_data_with_the_entity() -> Result<()> {
    let mut geometry = trigger_geometry();
    geometry["entities"]
        .as_array_mut()
        .unwrap()
        .retain(|entity| entity["id"] != "observer");
    let manifest = json!({"version":1,"title":"Edit trigger","default_scene":"main","scenes":[
        {"id":"main","title":"Main","background":[0,0,0],"geometry":geometry}
    ]});
    let mut edit = EditSession::read_manifest(manifest.to_string().as_bytes())?;
    let original = edit.manifest_json()?;
    let mut invalid = edit.project().scenes[0]
        .entities()
        .unwrap()
        .entities
        .iter()
        .find(|entity| entity.id == "gate")
        .unwrap()
        .components
        .box_trigger_3d()
        .unwrap()
        .clone();
    invalid.membership = Some(vec![zeph_asset::AssetId::parse("world/missing")?]);
    assert!(
        edit.execute(EditCommand::SetEntityProperty {
            scene: "main".into(),
            entities: vec!["gate".into()],
            property: EntityPropertyEdit::BoxTrigger3d {
                value: Box::new(invalid)
            },
        })
        .is_err()
    );
    assert_eq!(edit.manifest_json()?, original);
    assert!(
        edit.execute(EditCommand::SetEntityProperty {
            scene: "main".into(),
            entities: vec!["gate".into()],
            property: EntityPropertyEdit::ComponentPresence {
                component: BOX_COLLIDER_3D_ID.into(),
                present: true,
            },
        })
        .is_err()
    );
    assert_eq!(edit.manifest_json()?, original);
    edit.execute(EditCommand::DeleteEntity {
        scene: "main".into(),
        entity: "gate".into(),
    })?;
    assert!(
        !edit.project().scenes[0]
            .entities()
            .unwrap()
            .entities
            .iter()
            .any(|entity| entity.id == "gate")
    );
    edit.execute(EditCommand::Undo {})?;
    assert_eq!(edit.manifest_json()?, original);
    let reopened = Project::read_manifest(original.as_slice())?;
    assert_eq!(
        reopened.scenes[0].entities(),
        edit.project().scenes[0].entities()
    );
    Ok(())
}
