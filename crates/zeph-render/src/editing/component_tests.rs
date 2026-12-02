use serde_json::{Value, json};

use super::*;
use crate::{
    SceneRenderer,
    components::{
        BOX_COLLIDER_2D_ID, BOX_COLLIDER_3D_ID, ComponentValue, LUAU_SCRIPT_ID, RIGID_BODY_3D_ID,
        SHARED_VISUAL_ID, VISUAL_OFFSET_ID, WASM_SCRIPT_ID,
    },
    script_properties::ScriptValue,
};

#[test]
fn component_migration_preserves_ids_and_owned_package_records() -> Result<()> {
    let legacy = json!({"type": SHARED_VISUAL_ID, "version": 1, "fields": {"entity": "source"}, "required": false});
    let unknown = json!({"type": SHARED_VISUAL_ID, "version": 9, "fields": {"options": [1, null]}, "required": false});
    let generated = json!({"type": SHARED_VISUAL_ID, "version": 1, "fields": {"mesh": null}});
    let mut raw = project(json!([
        {"id":"source", "name":"Cube", "visual":{"type":"cube"}},
        {"id":"receiver", "name":"Receiver", "components":[legacy]},
        {"id":"unknown", "name":"Unknown", "components":[unknown.clone()]},
        {"id":"placed", "name":"Placed"}
    ]));
    raw["prefabs"] = json!({
        "kit": {"version":1,"entities":[{"id":"part","name":"Part","components":[generated]}]},
        "sample-kit": {"version":1,"entities":[{"id":"part","name":"Part","components":[generated]}]}
    });
    raw["recipes"] =
        json!({"sample-recipe":{"version":1,"revision":1,"title":"Sample","prefab":"sample-kit"}});
    let hash = "0".repeat(64);
    raw["recipe_packages"] = json!({"sample":{
        "version":1,"fingerprint":hash,"prefabs":{"sample-kit":hash},"recipes":{"sample-recipe":hash}
    }});
    raw["scenes"][0]["geometry"]["prefab_instances"] = json!([{
        "anchor":"placed", "prefab":"sample-kit", "overrides":{"part":{"components":{(SHARED_VISUAL_ID):legacy}}},
        "recipe":{"recipe":"sample-recipe","version":1,"revision":1,"parameters":{},"generated":{"part":{"components":{(SHARED_VISUAL_ID):generated}}}}
    }]);
    let mut editor = session(&raw)?;
    let initial = editor.manifest_json()?;
    let migration = editor.preview_component_migration()?;
    assert_eq!(migration.steps().len(), 1);
    let step = &migration.steps()[0];
    assert_eq!((step.from_version, step.to_version), (1, 2));
    assert_eq!(
        (
            step.scene_entities,
            step.prefab_entities,
            step.instance_overrides,
            step.recipe_overrides,
            step.package_entities_preserved
        ),
        (1, 1, 1, 1, 1)
    );
    assert_eq!(
        editor.preview_component_migration()?.manifest(),
        migration.manifest()
    );
    assert_eq!(editor.manifest_json()?, initial);
    assert!(!editor.is_dirty());

    let bytes = migration.manifest().context("missing migrated document")?;
    let migrated = EditSession::read_manifest(bytes)?;
    let before_scene = editor.inspect_scene("workshop")?.scene.entities().unwrap();
    let after_scene = migrated
        .inspect_scene("workshop")?
        .scene
        .entities()
        .unwrap();
    assert_eq!(before_scene.entities.len(), after_scene.entities.len());
    for (before, after) in before_scene.entities.iter().zip(&after_scene.entities) {
        assert_eq!(before.id, after.id);
        assert_eq!(
            before.components.shared_visual_source(),
            after.components.shared_visual_source()
        );
    }
    let linked = after_scene
        .entities
        .iter()
        .find(|entity| after_scene.prefab_member(&entity.id).is_some())
        .unwrap();
    assert_eq!(linked.components.shared_visual_source(), Some("source"));
    assert_eq!(
        linked.components.get(SHARED_VISUAL_ID).unwrap().version(),
        2
    );
    let manifest: Value = serde_json::from_slice(bytes)?;
    let before: Value = serde_json::from_slice(&initial)?;
    assert_eq!(
        manifest["prefabs"]["sample-kit"],
        before["prefabs"]["sample-kit"]
    );
    assert_eq!(manifest["recipe_packages"], before["recipe_packages"]);
    let geometry = &manifest["scenes"][0]["geometry"];
    assert_eq!(
        geometry["entities"][1]["components"][0]["fields"],
        json!({"source_entity": "source"})
    );
    assert_eq!(geometry["entities"][2]["components"][0], unknown);
    assert_eq!(
        geometry["prefab_instances"][0]["recipe"]["generated"]["part"]["components"]
            [SHARED_VISUAL_ID]["fields"],
        json!({"mesh_asset":null})
    );
    assert!(migrated.preview_component_migration()?.manifest().is_none());
    assert_via_export(&migrated)?;

    editor.begin_transaction()?;
    assert!(editor.preview_component_migration().is_err());
    editor.cancel_transaction()?;
    assert_eq!(editor.manifest_json()?, initial);
    Ok(())
}

fn shared_source(source: Option<&str>) -> EntityPropertyEdit {
    EntityPropertyEdit::Component {
        component: SHARED_VISUAL_ID.into(),
        property: "entity".into(),
        value: source.map(|id| ComponentValue::Reference(id.into())),
    }
}

fn project(entities: Value) -> Value {
    json!({
        "version": 1, "title": "Components", "default_scene": "workshop",
        "scenes": [{
            "id": "workshop", "title": "Workshop", "background": [0, 0, 0],
            "geometry": {"type": "entities", "entities": entities}
        }]
    })
}

fn session(document: &Value) -> Result<EditSession> {
    EditSession::read_manifest(serde_json::to_vec(document)?.as_slice())
}

fn property(entities: &[&str], property: EntityPropertyEdit) -> EditCommand {
    EditCommand::SetEntityProperty {
        scene: "workshop".into(),
        entities: entities.iter().map(|id| (*id).into()).collect(),
        property,
    }
}

fn offset_field(field: &str, value: Option<ComponentValue>) -> EntityPropertyEdit {
    EntityPropertyEdit::Component {
        component: VISUAL_OFFSET_ID.into(),
        property: field.into(),
        value,
    }
}

#[test]
fn grouped_component_fields_validate_every_target_and_undo_together() -> Result<()> {
    let document = project(json!([
        {"id":"a","name":"A","components":[{"type":VISUAL_OFFSET_ID,"version":1,"fields":{"x":2}}]},
        {"id":"b","name":"B","components":[{"type":VISUAL_OFFSET_ID,"version":1,"fields":{"enabled":false,"z":3}}]},
        {"id":"c","name":"C"}
    ]));
    let mut editor = session(&document)?;
    let initial = editor.manifest_json()?;
    let edit = |ids: &[&str], y| {
        property(
            ids,
            EntityPropertyEdit::ComponentFields {
                component: VISUAL_OFFSET_ID.into(),
                fields: [
                    ("x".into(), None),
                    ("y".into(), Some(ComponentValue::Number(y))),
                ]
                .into(),
            },
        )
    };
    assert!(editor.execute(edit(&["a", "b"], 65.0)).is_err());
    assert!(editor.execute(edit(&["a", "c"], 4.0)).is_err());
    assert_eq!(editor.manifest_json()?, initial);
    assert!(!editor.can_undo());
    editor.execute(edit(&["a", "b"], 4.0))?;
    let current = editor.manifest_json()?;
    let data: Value = serde_json::from_slice(&current)?;
    let entities = &data["scenes"][0]["geometry"]["entities"];
    assert_eq!(entities[0]["components"][0]["fields"], json!({"y":4.0}));
    assert_eq!(
        entities[1]["components"][0]["fields"],
        json!({"enabled":false,"y":4.0,"z":3})
    );
    editor.execute(edit(&["a", "b"], 4.0))?;
    editor.execute(EditCommand::Undo {})?;
    assert_eq!(editor.manifest_json()?, initial);
    assert!(!editor.can_undo());
    editor.execute(EditCommand::Redo {})?;
    assert_eq!(editor.manifest_json()?, current);
    Ok(())
}

#[test]
fn component_multi_edit_is_atomic_and_undoable() -> Result<()> {
    let document = project(json!([
        {"id":"a","name":"A","components":[{"type":VISUAL_OFFSET_ID,"version":1,"fields":{"y":2}}]},
        {"id":"b","name":"B"}
    ]));
    let mut editor = session(&document)?;
    let start = editor.manifest_json()?;
    let both = ["a", "b"];
    let edit = || property(&both, offset_field("x", Some(ComponentValue::Number(1.25))));
    assert!(editor.execute(edit()).is_err());
    assert_eq!(editor.manifest_json()?, start);
    assert!(!editor.can_undo());

    editor.execute(property(
        &both,
        EntityPropertyEdit::ComponentPresence {
            component: VISUAL_OFFSET_ID.into(),
            present: true,
        },
    ))?;
    let attached = editor.manifest_json()?;
    editor.execute(edit())?;
    let edited = editor.manifest_json()?;
    let entities = &editor.project().scenes[0].entities().unwrap().entities;
    assert_eq!(entities[0].components.visual_offset(), [1.25, 2.0, 0.0]);
    assert_eq!(entities[1].components.visual_offset(), [1.25, 0.0, 0.0]);
    assert!(
        editor
            .execute(property(
                &both,
                offset_field("x", Some(ComponentValue::Bool(true)))
            ))
            .is_err()
    );
    assert_eq!(editor.manifest_json()?, edited);
    editor.execute(EditCommand::Undo {})?;
    assert_eq!(editor.manifest_json()?, attached);
    editor.execute(EditCommand::Redo {})?;
    assert_eq!(editor.manifest_json()?, edited);
    editor.execute(property(&both, offset_field("x", None)))?;
    assert_eq!(editor.manifest_json()?, attached);
    Ok(())
}

#[test]
fn rigid_body_3d_activates_under_a_fixed_uniform_parent_and_rejects_collider_descendants()
-> Result<()> {
    let mut document = project(json!([
        {"id":"parent","name":"Parent","transform":{"rotation_degrees":[0,15,0],"scale":[2,1,2]}},
        {"id":"prop","name":"Prop","parent":"parent","transform":{"scale":[0.5,-1,0.25]}},
        {"id":"art","name":"Art","parent":"prop","visual":{"type":"cube"}},
        {"id":"xy","name":"XY","components":[{"type":BOX_COLLIDER_2D_ID,"version":1}]}
    ]));
    document["scenes"][0]["projection"] = json!("orthographic");
    let mut edit = session(&document)?;
    let presence = |entity, component: &str| {
        property(
            &[entity],
            EntityPropertyEdit::ComponentPresence {
                component: component.into(),
                present: true,
            },
        )
    };
    edit.execute(presence("prop", RIGID_BODY_3D_ID))?;
    let staged = edit.manifest_json()?;
    let rejected = edit
        .execute(presence("prop", BOX_COLLIDER_3D_ID))
        .unwrap_err();
    assert!(format!("{rejected:#}").contains("uniform parent world scale"));
    assert_eq!(edit.manifest_json()?, staged);
    document["scenes"][0]["geometry"]["entities"][0]["transform"]["scale"] = json!([-2, 2, 2]);
    let mut edit = session(&document)?;
    edit.execute(presence("prop", BOX_COLLIDER_3D_ID))?;
    let fixed = edit.manifest_json()?;
    edit.execute(presence("prop", RIGID_BODY_3D_ID))?;
    let active = edit.manifest_json()?;
    let uneven_scale = property(
        &["parent"],
        EntityPropertyEdit::Transform {
            property: EntityTransformField::Scale,
            axis: EntityAxis::Y,
            value: 1.0,
        },
    );
    let rejected = edit.execute(uneven_scale).unwrap_err();
    assert!(format!("{rejected:#}").contains("uniform parent world scale"));
    assert_eq!(edit.manifest_json()?, active);
    for component in [BOX_COLLIDER_3D_ID, BOX_COLLIDER_2D_ID] {
        let rejected = edit.execute(presence("art", component)).unwrap_err();
        assert!(format!("{rejected:#}").contains("fixed"));
        assert_eq!(edit.manifest_json()?, active);
    }
    edit.execute(EditCommand::Undo {})?;
    assert_eq!(edit.manifest_json()?, fixed);
    edit.execute(EditCommand::Redo {})?;
    assert_eq!(edit.manifest_json()?, active);
    let reopened = EditSession::read_manifest(active.as_slice())?;
    assert_eq!(reopened.manifest_json()?, active);
    Ok(())
}

#[test]
fn rigid_body_3d_preserves_legacy_checkpoint_and_trial_target_roles() -> Result<()> {
    let mut document = project(json!([
        {"id":"actor","name":"Character"},
        {"id":"checkpoint","name":"Checkpoint"},
        {"id":"spawn","name":"Spawn"},
        {"id":"target","name":"Trial target"},
        {"id":"target-group","name":"Group","parent":"target"},
        {"id":"target-prop","name":"Prop","parent":"target-group","visual":{"type":"cube"}},
        {"id":"checkpoint-prop","name":"Prop","parent":"checkpoint","visual":{"type":"cube"}}
    ]));
    let character = json!({
        "actor":"actor","colliders":[],
        "checkpoints":[{"entity":"checkpoint","spawn":"spawn"}],
        "trial":{
            "ability":{"targeting":{"kind":"ray","range":2.0},"damage":6,"cooldown_ticks":10},
            "team":1,"health":100,"targets":[{"entity":"target","team":2,"health":6,"radius":0.25}]
        }
    });
    document["scenes"][0]["geometry"]["character"] = character.clone();
    let attach = |entity, component: &str| {
        property(
            &[entity],
            EntityPropertyEdit::ComponentPresence {
                component: component.into(),
                present: true,
            },
        )
    };
    for (id, message) in [
        ("checkpoint", "checkpoint target"),
        ("spawn", "checkpoint spawn"),
        ("target", "Trial target."),
        ("target-prop", "Trial target branch"),
    ] {
        for (first, second) in [
            (RIGID_BODY_3D_ID, BOX_COLLIDER_3D_ID),
            (BOX_COLLIDER_3D_ID, RIGID_BODY_3D_ID),
        ] {
            let mut edit = session(&document)?;
            edit.execute(attach(id, first))?;
            let staged = edit.manifest_json()?;
            let error = edit.execute(attach(id, second)).unwrap_err();
            assert!(format!("{error:#}").contains(message), "{error:#}");
            assert_eq!(edit.manifest_json()?, staged);
            assert_eq!(
                EditSession::read_manifest(staged.as_slice())?.manifest_json()?,
                staged
            );
        }
    }

    let mut edit = session(&document)?;
    edit.execute(attach("checkpoint-prop", RIGID_BODY_3D_ID))?;
    edit.execute(attach("checkpoint-prop", BOX_COLLIDER_3D_ID))?;
    document["scenes"][0]["geometry"]
        .as_object_mut()
        .unwrap()
        .remove("character");
    let mut edit = session(&document)?;
    edit.execute(attach("target-prop", RIGID_BODY_3D_ID))?;
    edit.execute(attach("target-prop", BOX_COLLIDER_3D_ID))?;
    let active = edit.manifest_json()?;
    let error = edit
        .execute(EditCommand::SetCharacter {
            scene: "workshop".into(),
            character: Some(Box::new(serde_json::from_value(character)?)),
        })
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("Trial target branch"),
        "{error:#}"
    );
    assert_eq!(edit.manifest_json()?, active);
    Ok(())
}

#[test]
fn unknown_required_components_survive_authoring_and_block_runtime() -> Result<()> {
    let opaque = json!({
        "type":"vendor/fluid","version":4,"required":true,
        "fields":{"shape":{"channels":[true, 23, "future", null]}}
    });
    let document = project(json!([{"id":"a","name":"A","components":[opaque.clone()]}]));
    let mut editor = session(&document)?;
    editor.execute(property(
        &["a"],
        EntityPropertyEdit::Name {
            value: "Edited".into(),
        },
    ))?;
    let saved = editor.manifest_json()?;
    assert_eq!(
        serde_json::from_slice::<Value>(&saved)?["scenes"][0]["geometry"]["entities"][0]["components"]
            [0],
        opaque
    );
    let mut saved = Project::read_manifest(saved.as_slice())?;
    SceneRenderer::authored(&saved, 0)?;
    let error = SceneRenderer::new(&saved, 0)
        .err()
        .context("unexpected runtime success")?;
    assert!(format!("{error:#}").contains("vendor/fluid"));
    let error = saved.export_manifest().unwrap_err();
    assert!(format!("{error:#}").contains("schema version 4 is unavailable"));

    editor.execute(property(
        &["a"],
        EntityPropertyEdit::ComponentPresence {
            component: "vendor/fluid".into(),
            present: false,
        },
    ))?;
    SceneRenderer::new(editor.project(), 0)?;
    editor.execute(EditCommand::Undo {})?;
    assert!(SceneRenderer::new(editor.project(), 0).is_err());
    Ok(())
}

#[test]
fn linked_component_overrides_roundtrip_promote_and_detach() -> Result<()> {
    let mut document = project(json!([{"id":"kit-instance","name":"Kit"}]));
    document["prefabs"] = json!({
        "kit":{"version":1,"entities":[
            {"id":"part","name":"Part","visual":{"type":"cube"},
             "components":[{"type":VISUAL_OFFSET_ID,"version":1,"fields":{"z":-1}}]}
        ]}
    });
    document["scenes"][0]["geometry"]["prefab_instances"] =
        json!([{"anchor":"kit-instance","prefab":"kit"}]);
    let mut editor = session(&document)?;
    let member =
        |editor: &EditSession| editor.project().scenes[0].entities().unwrap().entities[1].clone();
    let part = member(&editor).id;
    editor.execute(property(
        &[&part],
        offset_field("x", Some(ComponentValue::Number(2.0))),
    ))?;
    let edited = editor.manifest_json()?;
    let reopened = EditSession::read_manifest(edited.as_slice())?;
    assert_eq!(
        member(&reopened).components.visual_offset(),
        [2.0, 0.0, -1.0]
    );
    assert_via_export(&reopened)?;
    editor.execute(EditCommand::ApplyPrefabOverrides {
        scene: "workshop".into(),
        instance: "kit-instance".into(),
    })?;
    editor.execute(EditCommand::DetachPrefab {
        scene: "workshop".into(),
        instance: "kit-instance".into(),
    })?;
    assert_eq!(member(&editor).components.visual_offset(), [2.0, 0.0, -1.0]);
    assert_via_export(&editor)
}

fn assert_via_export(editor: &EditSession) -> Result<()> {
    let mut project = Project::read_manifest(editor.manifest_json()?.as_slice())?;
    project.export_manifest()?;
    SceneRenderer::new(&project, 0)?;
    Ok(())
}

#[test]
fn shared_visual_edits_and_branch_copies_preserve_scene_references() -> Result<()> {
    let mut editor = session(&project(json!([
        {"id":"a","name":"A","components":[{"type":SHARED_VISUAL_ID,"version":1}]},
        {"id":"b","name":"B","visual":{"type":"cube"},
         "components":[{"type":SHARED_VISUAL_ID,"version":1}]}
    ])))?;
    let start = editor.manifest_json()?;
    for edit in [
        property(&["a"], shared_source(Some("missing"))),
        property(&["a", "b"], shared_source(Some("b"))),
    ] {
        assert!(editor.execute(edit).is_err());
        assert_eq!(editor.manifest_json()?, start);
        assert!(!editor.can_undo());
    }
    editor.execute(property(&["a"], shared_source(Some("b"))))?;
    let linked = editor.manifest_json()?;
    let delete_source = || EditCommand::DeleteEntity {
        scene: "workshop".into(),
        entity: "b".into(),
    };
    assert!(editor.execute(delete_source()).is_err());
    assert!(editor.copy_entities("workshop", &["a".into()]).is_err());
    let capture = |entities| EditCommand::CapturePrefab {
        scene: "workshop".into(),
        prefab: "pair".into(),
        entities,
    };
    assert!(editor.execute(capture(vec!["a".into()])).is_err());
    assert_eq!(editor.manifest_json()?, linked);
    let both = vec!["a".into(), "b".into()];
    let clipboard = editor.copy_entities("workshop", &both)?;
    for (edit, expected) in [
        (
            EditCommand::DuplicateEntities {
                scene: "workshop".into(),
                entities: vec!["a".into()],
            },
            "b",
        ),
        (
            EditCommand::DuplicateEntities {
                scene: "workshop".into(),
                entities: both.clone(),
            },
            "b-copy",
        ),
        (
            EditCommand::PasteEntities {
                scene: "workshop".into(),
                parent: None,
                clipboard: Box::new(clipboard),
            },
            "b-copy",
        ),
    ] {
        editor.execute(edit)?;
        let scene = editor.project().scenes[0].entities().unwrap();
        let copy = scene
            .entities
            .iter()
            .find(|row| row.id == "a-copy")
            .unwrap();
        assert_eq!(copy.components.shared_visual_source(), Some(expected));
        assert_eq!(
            scene.visual_resolver()(copy),
            Some(&crate::EntityVisual::Cube)
        );
        editor.execute(EditCommand::Undo {})?;
        assert_eq!(editor.manifest_json()?, linked);
    }
    editor.execute(capture(both))?;
    assert_eq!(
        editor.project().prefabs["pair"].entities[0]
            .components
            .shared_visual_source(),
        Some("b")
    );
    editor.execute(property(&["a"], shared_source(None)))?;
    editor.execute(delete_source())?;
    assert_via_export(&editor)
}

#[test]
fn shared_visual_nested_prefab_paths_and_local_override_promotion_round_trip() -> Result<()> {
    let mut document = project(json!([
        {"id":"outer-instance","name":"Outer"},
        {"id":"external","name":"Outside source","visual":{"type":"cube"}}
    ]));
    document["prefabs"] = json!({
        "inner":{"version":1,"entities":[
            {"id":"source","name":"Nested source","visual":{"type":"cube"}},
            {"id":"copy","name":"Nested consumer",
             "components":[{"type":SHARED_VISUAL_ID,"version":1,"fields":{"entity":"source"}}]}
        ]},
        "outer":{"version":1,"entities":[
            {"id":"nested","name":"Nested"},
            {"id":"receiver","name":"Receiver","components":[{"type":SHARED_VISUAL_ID,"version":1}]}
        ],"instances":[{"anchor":"nested","prefab":"inner"}]}
    });
    document["scenes"][0]["geometry"]["prefab_instances"] =
        json!([{"anchor":"outer-instance","prefab":"outer"}]);
    let mut editor = session(&document)?;
    let entity = |editor: &EditSession, name: &str| {
        editor.project().scenes[0]
            .entities()
            .unwrap()
            .entities
            .iter()
            .find(|row| row.name == name)
            .unwrap()
            .clone()
    };
    let receiver = entity(&editor, "Receiver").id;
    let source = entity(&editor, "Nested source").id;
    assert_eq!(
        entity(&editor, "Nested consumer")
            .components
            .shared_visual_source(),
        Some(source.as_str())
    );
    let apply = || EditCommand::ApplyPrefabOverrides {
        scene: "workshop".into(),
        instance: "outer-instance".into(),
    };
    editor.execute(property(&[&receiver], shared_source(Some("external"))))?;
    let state = editor.manifest_json()?;
    let error = editor.execute(apply()).unwrap_err();
    assert!(format!("{error:#}").contains("outside instance"));
    assert_eq!(editor.manifest_json()?, state);
    editor.execute(property(&[&receiver], shared_source(Some(&source))))?;
    let clipboard = editor.copy_entities("workshop", &["outer-instance".into()])?;
    editor.execute(EditCommand::PasteEntities {
        scene: "workshop".into(),
        parent: None,
        clipboard: Box::new(clipboard),
    })?;
    let scene = editor.project().scenes[0].entities().unwrap();
    let copied = |path: &str| {
        scene
            .entities
            .iter()
            .find(|row| {
                scene.prefab_member(&row.id).is_some_and(|member| {
                    member.anchor == "outer-instance-copy" && member.source == path
                })
            })
            .unwrap()
    };
    assert_eq!(
        copied("receiver").components.shared_visual_source(),
        Some(copied("nested/source").id.as_str())
    );
    editor.execute(EditCommand::Undo {})?;
    editor.execute(apply())?;
    assert_eq!(
        editor.project().prefabs["outer"].entities[1]
            .components
            .shared_visual_source(),
        Some("nested/source")
    );
    let mut reopened = EditSession::read_manifest(editor.manifest_json()?.as_slice())?;
    reopened.execute(EditCommand::DetachPrefab {
        scene: "workshop".into(),
        instance: "outer-instance".into(),
    })?;
    assert_eq!(
        entity(&reopened, "Receiver")
            .components
            .shared_visual_source(),
        Some(source.as_str())
    );
    assert_via_export(&reopened)
}

#[test]
fn script_entity_links_validate_and_remap_through_editing_and_exports() -> Result<()> {
    for (component, field) in [
        (LUAU_SCRIPT_ID, "script_property/script/door/target"),
        (WASM_SCRIPT_ID, "script_property/plugin/door/target"),
    ] {
        let mut editor = session(&project(json!([
            {"id":"owner","name":"Owner","components":[{"type":component,"version":1}]},
            {"id":"door","name":"Door"}
        ])))?;
        let assign = |target: Option<&str>| {
            property(
                &["owner"],
                EntityPropertyEdit::Component {
                    component: component.into(),
                    property: field.into(),
                    value: target
                        .map(|id| ComponentValue::Script(ScriptValue::Entity(Some(id.into())))),
                },
            )
        };
        let target = |editor: &EditSession, entity: &str| {
            let scene = editor.project().scenes[0].entities().unwrap();
            scene
                .entities
                .iter()
                .find(|row| row.id == entity)
                .unwrap()
                .components
                .get(component)
                .unwrap()
                .fields()
                .get(field)
                .cloned()
        };
        let start = editor.manifest_json()?;
        assert!(editor.execute(assign(Some("other-scene"))).is_err());
        assert!(!editor.can_undo());
        assert_eq!(editor.manifest_json()?, start);
        editor.execute(assign(Some("owner")))?;
        editor.execute(assign(Some("door")))?;
        let linked = editor.manifest_json()?;
        let encoded = |id| Some(json!({"type":"entity","value":id}));
        assert_eq!(target(&editor, "owner"), encoded("door"));
        assert!(editor.copy_entities("workshop", &["owner".into()]).is_err());
        let delete = || EditCommand::DeleteEntity {
            scene: "workshop".into(),
            entity: "door".into(),
        };
        let error = editor.execute(delete()).unwrap_err();
        assert!(format!("{error:#}").contains("script property \"target\""));
        assert_eq!(editor.manifest_json()?, linked);

        editor.execute(EditCommand::RenameEntity {
            scene: "workshop".into(),
            entity: "door".into(),
            name: "New Door".into(),
        })?;
        assert_eq!(target(&editor, "owner"), encoded("door"));
        editor.execute(EditCommand::Undo {})?;
        let both = vec!["owner".into(), "door".into()];
        let clipboard = editor.copy_entities("workshop", &both)?;
        for (command, expected) in [
            (
                EditCommand::DuplicateEntities {
                    scene: "workshop".into(),
                    entities: vec!["owner".into()],
                },
                "door",
            ),
            (
                EditCommand::DuplicateEntities {
                    scene: "workshop".into(),
                    entities: both,
                },
                "door-copy",
            ),
            (
                EditCommand::PasteEntities {
                    scene: "workshop".into(),
                    parent: None,
                    clipboard: Box::new(clipboard),
                },
                "door-copy",
            ),
        ] {
            editor.execute(command)?;
            assert_eq!(target(&editor, "owner-copy"), encoded(expected));
            editor.execute(EditCommand::Undo {})?;
            assert_eq!(editor.manifest_json()?, linked);
        }
        let reopened = EditSession::read_manifest(&linked[..])?;
        assert_eq!(target(&reopened, "owner"), encoded("door"));
        assert_via_export(&reopened)?;
        editor.execute(assign(None))?;
        editor.execute(delete())?;
        editor.execute(EditCommand::Undo {})?;
        editor.execute(EditCommand::Undo {})?;
        assert_eq!(editor.manifest_json()?, linked);
    }
    Ok(())
}

#[test]
fn script_entity_prefab_overrides_promote_local_paths_and_keep_scene_ids_on_detach() -> Result<()> {
    const FIELD: &str = "script_property/script/door/target";
    let mut document = project(json!([
        {"id":"placed","name":"Placed"}, {"id":"external","name":"External"}
    ]));
    document["prefabs"] = json!({
        "inner":{"version":1,"entities":[{"id":"door","name":"Nested door"}]},
        "outer":{"version":1,"entities":[
            {"id":"nested","name":"Nested"},
            {"id":"owner","name":"Owner","components":[{"type":LUAU_SCRIPT_ID,"version":1}]}
        ],"instances":[{"anchor":"nested","prefab":"inner"}]}
    });
    document["scenes"][0]["geometry"]["prefab_instances"] =
        json!([{"anchor":"placed","prefab":"outer"}]);
    let mut editor = session(&document)?;
    let scene = editor.project().scenes[0].entities().unwrap();
    let id = |name| {
        scene
            .entities
            .iter()
            .find(|entity| entity.name == name)
            .unwrap()
            .id
            .clone()
    };
    let (owner, door) = (id("Owner"), id("Nested door"));
    let assign = |id: &str| {
        property(
            &[&owner],
            EntityPropertyEdit::Component {
                component: LUAU_SCRIPT_ID.into(),
                property: FIELD.into(),
                value: Some(ComponentValue::Script(ScriptValue::Entity(Some(id.into())))),
            },
        )
    };
    let promote = || EditCommand::ApplyPrefabOverrides {
        scene: "workshop".into(),
        instance: "placed".into(),
    };
    editor.execute(assign("external"))?;
    let external = editor.manifest_json()?;
    assert!(editor.execute(promote()).is_err());
    assert_eq!(editor.manifest_json()?, external);
    editor.execute(assign(&door))?;
    editor.execute(promote())?;
    let local_path = &editor.project().prefabs["outer"].entities[1]
        .components
        .get(LUAU_SCRIPT_ID)
        .unwrap()
        .fields()[FIELD];
    assert_eq!(*local_path, json!({"type":"entity","value":"nested/door"}));
    let mut reopened = EditSession::read_manifest(&editor.manifest_json()?[..])?;
    reopened.execute(EditCommand::DetachPrefab {
        scene: "workshop".into(),
        instance: "placed".into(),
    })?;
    let scene = reopened.project().scenes[0].entities().unwrap();
    let detached = scene
        .entities
        .iter()
        .find(|entity| entity.id == owner)
        .unwrap();
    assert_eq!(
        detached.components.get(LUAU_SCRIPT_ID).unwrap().fields()[FIELD],
        json!({"type":"entity","value":door})
    );
    assert_via_export(&reopened)
}
