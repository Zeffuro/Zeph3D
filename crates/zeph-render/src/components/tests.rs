use serde_json::json;

use super::*;
use crate::EntityVisual;

#[test]
fn box_trigger_actor_scope_preserves_legacy_component_records() -> Result<()> {
    let legacy = json!([{
        "type": BOX_TRIGGER_3D_ID,
        "version": 1,
        "required": false,
        "fields": {"connections": [], "membership": ["layer/goal"]}
    }]);
    let mut components: ComponentSet = serde_json::from_value(legacy.clone())?;
    let mut trigger = components.box_trigger_3d().unwrap().clone();
    assert!(!trigger.scene_character_only);
    components.set_box_trigger_3d(&trigger)?;
    assert_eq!(serde_json::to_value(&components)?, legacy);

    trigger.membership = Some(Vec::new());
    components.set_box_trigger_3d(&trigger)?;
    let edited = serde_json::to_value(&components)?;
    assert_eq!(edited[0]["version"], 1);
    assert_eq!(edited[0]["required"], false);
    assert_eq!(edited[0]["fields"], json!({"membership": []}));

    trigger.scene_character_only = true;
    components.set_box_trigger_3d(&trigger)?;
    let scoped = serde_json::to_value(&components)?;
    assert_eq!(scoped[0]["version"], 2);
    assert_eq!(scoped[0]["required"], false);
    assert_eq!(
        scoped[0]["fields"],
        json!({"membership": [], "scene_character_only": true})
    );
    let mut invalid = scoped.clone();
    invalid[0]["version"] = json!(1);
    assert!(serde_json::from_value::<ComponentSet>(invalid).is_err());
    let mut reopened: ComponentSet = serde_json::from_value(scoped)?;
    assert_eq!(reopened.box_trigger_3d(), Some(&trigger));

    trigger.scene_character_only = false;
    reopened.set_box_trigger_3d(&trigger)?;
    let cleared = serde_json::to_value(&reopened)?;
    assert_eq!(cleared[0]["version"], 2);
    assert_eq!(cleared[0]["fields"], edited[0]["fields"]);
    assert_eq!(reopened.box_trigger_3d(), Some(&trigger));
    Ok(())
}

#[test]
fn character_motor_box_fields_edit_atomically_and_preserve_the_capsule_profile() -> Result<()> {
    use crate::editing::{EditCommand, EditSession, PropertyPatch};

    let manifest = json!({
        "version": 1, "title": "Motor shapes", "default_scene": "world",
        "scenes": [{"id": "world", "title": "World", "background": [0, 0, 0],
            "geometry": {"type": "entities", "entities": [
                {"id": "actor", "name": "Actor", "components": [
                    {"type": CHARACTER_MOTOR_3D_ID, "version": 1, "fields": {"radius": 0.5}}
                ]}
            ]}}]
    });
    let mut session = EditSession::read_manifest(serde_json::to_vec(&manifest)?.as_slice())?;
    let initial = session.manifest_json()?;
    let patch = |session: &EditSession, fields: Value| {
        serde_json::from_value::<PropertyPatch>(json!({
            "revision": session.revision(),
            "edits": [{"scene": "world", "entities": ["actor"], "component": CHARACTER_MOTOR_3D_ID,
                "fields": fields}]
        }))
    };
    let settings = |session: &EditSession| {
        session.project().scenes[0].entities().unwrap().entities[0]
            .components
            .character_motor_3d()
            .unwrap()
    };
    assert_eq!(settings(&session).motor.shape, MotorShape3d::Capsule);
    for fields in [
        json!({"box": true, "width": 0.04}),
        json!({"box": true, "height": 0.04}),
        json!({"box": true, "depth": 0.04}),
    ] {
        let invalid = patch(&session, fields)?;
        assert!(session.apply_property_patch(invalid).is_err());
        assert_eq!(session.manifest_json()?, initial);
        assert!(!session.can_undo());
    }

    let fields = json!({"box": true, "width": 0.8, "height": 0.6, "depth": 0.9});
    let box_edit = patch(&session, fields)?;
    assert!(session.apply_property_patch(box_edit)?.changed);
    let authored = session.manifest_json()?;
    let restarted = EditSession::read_manifest(authored.as_slice())?;
    assert_eq!(
        settings(&restarted).motor.shape,
        MotorShape3d::Box {
            width: 0.8,
            depth: 0.9
        }
    );
    assert_eq!(settings(&restarted).motor.height, 0.6);
    assert_eq!(settings(&restarted).motor.radius, 0.5);

    let capsule_edit = patch(&session, json!({"box": null, "height": 1.7}))?;
    assert!(session.apply_property_patch(capsule_edit)?.changed);
    assert_eq!(settings(&session).motor.shape, MotorShape3d::Capsule);
    assert_eq!(settings(&session).motor.radius, 0.5);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, authored);
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, initial);
    session.execute(EditCommand::Redo {})?;
    assert_eq!(session.manifest_json()?, authored);
    Ok(())
}

#[test]
fn physics_2d_components_validate_and_round_trip() -> Result<()> {
    let mut components = ComponentSet::default();
    components.set_present(CHARACTER_BODY_2D_ID, true)?;
    components.set_present(TOP_DOWN_MOVEMENT_ID, true)?;
    components.set_present(BOX_COLLIDER_2D_ID, true)?;
    assert!(components.character_body_2d().unwrap().enabled);
    assert_eq!(
        components.top_down_movement(),
        Some(TopDownMovement { speed: 4.0 })
    );
    assert_eq!(
        components.collider_2d(),
        Some(Collider2d {
            shape: ColliderShape2d::Box {
                width: 1.0,
                height: 1.0
            },
            offset: glam::Vec2::ZERO,
            sensor: false,
        })
    );
    let original = components.clone();
    let bad_edit = [
        ("width".to_owned(), Some(ComponentValue::Number(2.0))),
        ("height".to_owned(), Some(ComponentValue::Number(0.0))),
    ]
    .into();
    assert!(
        components
            .set_fields(BOX_COLLIDER_2D_ID, &bad_edit)
            .is_err()
    );
    assert!(components.set_present(CIRCLE_COLLIDER_2D_ID, true).is_err());
    assert_eq!(components, original);
    assert!(
        serde_json::from_value::<ComponentSet>(json!([
            { "type": BOX_COLLIDER_2D_ID, "version": 1 },
            { "type": CIRCLE_COLLIDER_2D_ID, "version": 1 }
        ]))
        .is_err()
    );

    components.set_present(BOX_COLLIDER_2D_ID, false)?;
    components.set_present(CIRCLE_COLLIDER_2D_ID, true)?;
    components.set_fields(
        CIRCLE_COLLIDER_2D_ID,
        &[
            ("radius".to_owned(), Some(ComponentValue::Number(1.25))),
            ("offset_y".to_owned(), Some(ComponentValue::Number(-0.5))),
            ("sensor".to_owned(), Some(ComponentValue::Bool(true))),
        ]
        .into(),
    )?;
    components.set_field(
        CHARACTER_BODY_2D_ID,
        "enabled",
        Some(ComponentValue::Bool(false)),
    )?;
    let loaded: ComponentSet = serde_json::from_value(serde_json::to_value(&components)?)?;
    assert_eq!(loaded, components);
    assert!(!loaded.character_body_2d().unwrap().enabled);
    assert_eq!(
        loaded.collider_2d(),
        Some(Collider2d {
            shape: ColliderShape2d::Circle { radius: 1.25 },
            offset: glam::vec2(0.0, -0.5),
            sensor: true,
        })
    );
    Ok(())
}

#[test]
fn rigid_body_2d_excludes_movement_components_in_either_authoring_order() -> Result<()> {
    for other in [CHARACTER_BODY_2D_ID, TOP_DOWN_MOVEMENT_ID] {
        for (first, second) in [(other, RIGID_BODY_2D_ID), (RIGID_BODY_2D_ID, other)] {
            let mut components = ComponentSet::default();
            components.set_present(first, true)?;
            let before = components.clone();
            assert!(components.set_present(second, true).is_err());
            assert_eq!(components, before);
            assert!(
                serde_json::from_value::<ComponentSet>(json!([
                    {"type":first,"version":1}, {"type":second,"version":1}
                ]))
                .is_err()
            );
        }
    }
    Ok(())
}

#[test]
fn rigid_body_3d_component_defaults_round_trips_and_excludes_other_physics_owners() -> Result<()> {
    let mut components = ComponentSet::default();
    components.set_present(RIGID_BODY_3D_ID, true)?;
    assert_eq!(
        components.rigid_body_3d(),
        Some(RigidBody3d { gravity_scale: 1.0 })
    );
    components.set_present(BOX_COLLIDER_3D_ID, true)?;
    for gravity_scale in [0.0, -0.5, 0.25] {
        components.set_field(
            RIGID_BODY_3D_ID,
            "gravity_scale",
            Some(ComponentValue::Number(gravity_scale)),
        )?;
        let reopened: ComponentSet = serde_json::from_value(serde_json::to_value(&components)?)?;
        assert_eq!(
            reopened.rigid_body_3d(),
            Some(RigidBody3d { gravity_scale })
        );
        assert!(reopened.has_box_collider_3d());
    }
    let before = components.clone();
    assert!(
        components
            .set_field(
                RIGID_BODY_3D_ID,
                "gravity_scale",
                Some(ComponentValue::Number(101.0))
            )
            .is_err()
    );
    assert_eq!(components, before);
    for other in [
        CHARACTER_MOTOR_3D_ID,
        CHARACTER_BODY_2D_ID,
        RIGID_BODY_2D_ID,
        BOX_COLLIDER_2D_ID,
        CIRCLE_COLLIDER_2D_ID,
        TOP_DOWN_MOVEMENT_ID,
    ] {
        for (first, second) in [(other, RIGID_BODY_3D_ID), (RIGID_BODY_3D_ID, other)] {
            let mut components = ComponentSet::default();
            components.set_present(first, true)?;
            let before = components.clone();
            assert!(components.set_present(second, true).is_err());
            assert_eq!(components, before);
            assert!(
                serde_json::from_value::<ComponentSet>(json!([
                    {"type":first,"version":1}, {"type":second,"version":1}
                ]))
                .is_err()
            );
        }
    }
    Ok(())
}

#[test]
fn grouped_reference_edits_reject_alias_collisions_for_both_schemas() -> Result<()> {
    for version in [1, 2] {
        let mut components: ComponentSet =
            serde_json::from_value(json!([{"type":SHARED_VISUAL_ID,"version":version}]))?;
        let original = components.clone();
        let edits = [("mesh".to_owned(), None), ("mesh_asset".to_owned(), None)].into();
        let error = components.set_fields(SHARED_VISUAL_ID, &edits).unwrap_err();
        assert!(error.to_string().contains("more than once"));
        assert_eq!(components, original);
    }
    Ok(())
}

#[test]
fn shared_visual_exposes_reference_metadata_and_round_trips() -> Result<()> {
    let schema = descriptor(SHARED_VISUAL_ID).unwrap();
    assert_eq!(
        serde_json::to_value(schema)?,
        json!({
            "id": SHARED_VISUAL_ID,
            "version": 2,
            "label": "Shared Visual",
            "fields": [
                { "id": "mesh_asset", "label": "Mesh", "kind": { "type": "asset", "namespace": "mesh" }, "default": null },
                { "id": "source_entity", "label": "Source entity", "kind": { "type": "entity" }, "default": null }
            ]
        })
    );
    assert_eq!(
        serde_json::from_value::<ComponentValue>(json!("mesh/testing"))?,
        ComponentValue::Reference("mesh/testing".to_owned())
    );
    assert_eq!(
        serde_json::from_value::<ComponentValue>(Value::Null)?,
        ComponentValue::Unset
    );

    let mut components = ComponentSet::default();
    components.set_present(SHARED_VISUAL_ID, true)?;
    assert_eq!(components.shared_visual_override(), None);
    assert_eq!(components.shared_visual_source(), None);
    components.set_field(
        SHARED_VISUAL_ID,
        "mesh",
        Some(ComponentValue::Reference("mesh/testing".to_owned())),
    )?;
    components.set_field(
        SHARED_VISUAL_ID,
        "entity",
        Some(ComponentValue::Reference("nested/shape".to_owned())),
    )?;
    let Some(EntityVisual::Mesh {
        asset,
        material: None,
    }) = components.shared_visual_override()
    else {
        panic!("expected a mesh override");
    };
    assert_eq!(asset.as_str(), "mesh/testing");
    assert_eq!(components.shared_visual_source(), Some("nested/shape"));
    let authored = serde_json::to_value(&components)?;
    assert_eq!(
        authored[0]["fields"],
        json!({ "mesh_asset": "mesh/testing", "source_entity": "nested/shape" })
    );
    assert_eq!(
        serde_json::from_value::<ComponentSet>(authored)?,
        components
    );

    components.set_field(SHARED_VISUAL_ID, "mesh", None)?;
    components.set_field(SHARED_VISUAL_ID, "entity", Some(ComponentValue::Unset))?;
    assert!(
        components
            .get(SHARED_VISUAL_ID)
            .unwrap()
            .fields()
            .is_empty()
    );
    assert_eq!(components.shared_visual_override(), None);
    assert_eq!(components.shared_visual_source(), None);
    Ok(())
}

#[test]
fn reference_validation_and_remapping_preserve_opaque_data() -> Result<()> {
    let raw = json!([
        {
            "type": SHARED_VISUAL_ID,
            "version": 1,
            "fields": { "mesh": "mesh/testing", "entity": "nested/source" },
            "required": true
        },
        {
            "type": "future/visual",
            "version": 2,
            "fields": { "entity": "nested/source" },
            "required": false
        }
    ]);
    let mut components = serde_json::from_value::<ComponentSet>(raw.clone())?;
    let original = components.clone();
    for (field, invalid, diagnostic) in [
        ("mesh", ComponentValue::Bool(true), "asset ID or null"),
        (
            "mesh",
            ComponentValue::Reference("texture/other".to_owned()),
            "must start with mesh/",
        ),
        (
            "mesh",
            ComponentValue::Reference("mesh".to_owned()),
            "must start with mesh/",
        ),
        (
            "mesh",
            ComponentValue::Reference("mesh/../other".to_owned()),
            "invalid asset ID",
        ),
        ("entity", ComponentValue::Number(1.0), "entity ID or null"),
        ("mesh", ComponentValue::Number(f32::NAN), "finite value"),
        (
            "entity",
            ComponentValue::Number(f32::INFINITY),
            "finite value",
        ),
        (
            "entity",
            ComponentValue::Reference("nested//source".to_owned()),
            "invalid entity ID",
        ),
        (
            "entity",
            ComponentValue::Reference("source/".to_owned()),
            "invalid entity ID",
        ),
        (
            "entity",
            ComponentValue::Reference("UPPER".to_owned()),
            "invalid entity ID",
        ),
        (
            "entity",
            ComponentValue::Reference("a".repeat(65)),
            "invalid entity ID",
        ),
        (
            "entity",
            ComponentValue::Reference("a/".repeat(16) + "b"),
            "exceeds 16 segments",
        ),
    ] {
        let error = components
            .set_field(SHARED_VISUAL_ID, field, Some(invalid))
            .unwrap_err()
            .to_string();
        assert!(error.contains(diagnostic), "{diagnostic}: {error}");
        assert_eq!(components, original);
    }

    assert!(
        components
            .remap_entity_references(|_| Some("bad ID".to_owned()))
            .is_err()
    );
    assert_eq!(components, original);
    components.remap_entity_references(|_| None)?;
    for (left, right) in components.iter().zip(original.iter()) {
        assert!(Arc::ptr_eq(&left.authored, &right.authored));
    }
    components.remap_entity_references(|reference| {
        assert_eq!(reference, "nested/source");
        Some("copy-source".to_owned())
    })?;
    assert_eq!(components.shared_visual_source(), Some("copy-source"));
    assert_eq!(
        components.shared_visual_override(),
        original.shared_visual_override()
    );
    assert_eq!(serde_json::to_value(&components)?[1], raw[1]);
    assert_eq!(original.shared_visual_source(), Some("nested/source"));

    let mut patch = original.get(SHARED_VISUAL_ID).unwrap().clone();
    patch.remap_entity_references(|_| Some("patch-source".to_owned()))?;
    assert_eq!(patch.shared_visual_source(), Some("patch-source"));
    assert_eq!(patch.fields()["entity"], "patch-source");
    assert_eq!(original.shared_visual_source(), Some("nested/source"));
    Ok(())
}

#[test]
fn latest_registered_data_defaults_and_mutates_atomically() -> Result<()> {
    let mut components = ComponentSet::default();
    components.set_present(VISUAL_OFFSET_ID, true)?;
    let fields = descriptor(VISUAL_OFFSET_ID).unwrap().fields;
    let record = components.get(VISUAL_OFFSET_ID).unwrap();
    assert_eq!(record.field(&fields[0]), ComponentValue::Bool(true));
    assert_eq!(record.field(&fields[1]), ComponentValue::Number(0.0));
    assert!(record.fields().is_empty());

    components.set_field(VISUAL_OFFSET_ID, "x", Some(ComponentValue::Number(2.5)))?;
    components.set_field(VISUAL_OFFSET_ID, "y", Some(ComponentValue::Number(-64.0)))?;
    assert_eq!(components.visual_offset(), [2.5, -64.0, 0.0]);
    let changed = components.clone();
    assert!(Arc::ptr_eq(
        &changed.get(VISUAL_OFFSET_ID).unwrap().authored,
        &components.get(VISUAL_OFFSET_ID).unwrap().authored,
    ));
    for (field, invalid) in [
        ("x", ComponentValue::Number(f32::NAN)),
        ("x", ComponentValue::Number(65.0)),
        ("x", ComponentValue::Bool(true)),
        ("enabled", ComponentValue::Number(1.0)),
        ("missing", ComponentValue::Number(0.0)),
    ] {
        assert!(
            components
                .set_field(VISUAL_OFFSET_ID, field, Some(invalid))
                .is_err()
        );
        assert_eq!(components, changed);
    }

    components.set_field(
        VISUAL_OFFSET_ID,
        "enabled",
        Some(ComponentValue::Bool(false)),
    )?;
    assert_eq!(components.visual_offset(), [0.0; 3]);
    assert!(!Arc::ptr_eq(
        &changed.get(VISUAL_OFFSET_ID).unwrap().authored,
        &components.get(VISUAL_OFFSET_ID).unwrap().authored,
    ));
    assert_eq!(changed.visual_offset(), [2.5, -64.0, 0.0]);
    components.set_field(VISUAL_OFFSET_ID, "enabled", None)?;
    assert_eq!(components, changed);
    components.set_field(VISUAL_OFFSET_ID, "x", None)?;
    assert_eq!(components.visual_offset(), [0.0, -64.0, 0.0]);
    let serialized = serde_json::to_value(&components)?;
    assert_eq!(serialized[0]["fields"], json!({ "y": -64.0 }));
    assert_eq!(
        serde_json::from_value::<ComponentSet>(serialized)?,
        components
    );
    components.set_present(VISUAL_OFFSET_ID, false)?;
    assert!(components.is_empty());
    Ok(())
}

#[test]
fn opaque_requested_schema_preserves_fields_and_enforces_required_gate() -> Result<()> {
    let raw = json!([
        {
            "type": "future/lighting",
            "version": 5,
            "fields": { "scale": [1, null, { "shadow": true }], "renderer": "testing" },
            "required": false
        },
        {
            "type": VISUAL_OFFSET_ID,
            "version": 2,
            "fields": { "enabled": "new-version-form", "unknown": [2, 1] },
            "required": true
        }
    ]);
    let mut components: ComponentSet = serde_json::from_value(raw.clone())?;
    assert_eq!(serde_json::to_value(&components)?, raw);
    assert_eq!(components.visual_offset(), [0.0; 3]);
    assert!(
        components
            .iter()
            .all(|record| record.descriptor().is_none())
    );
    assert!(components.set_present(VISUAL_OFFSET_ID, true).is_err());
    assert!(
        components
            .set_field(VISUAL_OFFSET_ID, "enabled", None)
            .is_err()
    );
    assert_eq!(serde_json::to_value(&components)?, raw);

    let error = components.validate_runtime().unwrap_err().to_string();
    assert!(error.contains(VISUAL_OFFSET_ID));
    assert!(error.contains("version 2"));
    components.set_present(VISUAL_OFFSET_ID, false)?;
    components.validate_runtime()?;
    assert_eq!(serde_json::to_value(&components)?[0], raw[0]);

    let required_by_default: ComponentSet = serde_json::from_value(json!([{
        "type": "future/lighting",
        "version": 5,
    }]))?;
    assert!(required_by_default.validate_runtime().is_err());
    Ok(())
}

#[test]
fn deserialization_rejects_malformed_and_oversized_records() {
    fn error(raw: Value) -> String {
        serde_json::from_slice::<ComponentSet>(&serde_json::to_vec(&raw).unwrap())
            .unwrap_err()
            .to_string()
    }

    for (record, diagnostic) in [
        (
            json!({ "type": "bare-name", "version": 1 }),
            "namespace/name",
        ),
        (
            json!({ "type": VISUAL_OFFSET_ID, "version": 0 }),
            "positive",
        ),
        (
            json!({ "type": VISUAL_OFFSET_ID, "version": 1, "fields": { "x": 64.00000001 } }),
            "field \"x\"",
        ),
        (
            json!({ "type": VISUAL_OFFSET_ID, "version": 1, "fields": { "old_x": 2.0 } }),
            "unknown field \"old_x\"",
        ),
        (
            json!({ "type": "ext/blob", "version": 3, "fields": { "value": "a".repeat(MAX_PAYLOAD_BYTES) } }),
            "JSON bytes",
        ),
        (
            json!({ "type": "ext/blob", "version": 3, "fields": { "value": vec![Value::Null; MAX_PAYLOAD_NODES + 1] } }),
            "values",
        ),
    ] {
        let error = error(json!([record]));
        assert!(error.contains(diagnostic), "{diagnostic}: {error}");
    }

    let nested = (0..MAX_PAYLOAD_DEPTH).fold(Value::Null, |value, _| json!([value]));
    assert!(
        error(json!([{
            "type": "ext/blob",
            "version": 3,
            "fields": { "value": nested }
        }]))
        .contains("levels")
    );
    assert!(
        error(json!([
            { "type": "ext/blob", "version": 1 },
            { "type": "ext/blob", "version": 2 }
        ]))
        .contains("duplicate component type")
    );

    let records = (0..=MAX_COMPONENTS)
        .map(|index| json!({ "type": format!("ext/component-{index}"), "version": 3 }))
        .collect();
    assert!(error(Value::Array(records)).contains("at most 16"));
}
