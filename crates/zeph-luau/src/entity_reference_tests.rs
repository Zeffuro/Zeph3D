use zeph_gameplay::{
    OutlineStyle,
    properties::{
        EntityProperties, PropertyKey, PropertyValue, ReferenceFrame,
        references::{NativeField, NativeKind},
    },
    script_properties::{Field, Instance, Rule, Value},
};

use super::{Capabilities, Script};

const PATROL_ID: &str = "showcase/patrol";
const PATROL_FIELDS: [NativeField; 3] = [
    NativeField {
        component: PATROL_ID,
        id: "enabled",
        kind: NativeKind::Bool,
        writable: true,
    },
    NativeField {
        component: PATROL_ID,
        id: "speed",
        kind: NativeKind::Number { min: 0.0, max: 8.0 },
        writable: true,
    },
    NativeField {
        component: PATROL_ID,
        id: "distance",
        kind: NativeKind::Number {
            min: 0.0,
            max: 100.0,
        },
        writable: false,
    },
];

fn snapshot_patrol(frame: &mut ReferenceFrame) {
    frame.snapshot_native(0, 0, Some(PropertyValue::Bool(true)));
    frame.snapshot_native(0, 1, Some(PropertyValue::Number(1.5)));
    frame.snapshot_native(0, 2, Some(PropertyValue::Number(3.0)));
}

fn script(source: &str) -> Result<Script, super::Error> {
    let declarations = [
        (
            "door",
            Rule::Entity,
            Value::Entity(Some("game-door".into())),
        ),
        (
            "alias",
            Rule::Entity,
            Value::Entity(Some("game-door".into())),
        ),
        ("unset", Rule::Entity, Value::Entity(None)),
        (
            "asset",
            Rule::Asset,
            Value::Asset(Some("door-image".into())),
        ),
    ];
    let (fields, values): (Vec<_>, Vec<_>) = declarations
        .into_iter()
        .map(|(name, rule, value)| {
            (
                Field {
                    name: name.into(),
                    rule,
                },
                value,
            )
        })
        .unzip();
    Script::new_with_declared_properties(
        "references",
        source,
        Capabilities::default(),
        Some(Instance::new(fields.into(), values).unwrap()),
    )
}

fn snapshot(outline: bool) -> EntityProperties {
    EntityProperties {
        translation: [1.0, 2.0, 3.0],
        rotation: Default::default(),
        scale: [1.0; 3],
        rotation_driven: false,
        outline: outline.then_some(OutlineStyle {
            enabled: false,
            width: 2.0,
            color: [0.0, 0.25, 0.5],
            pixelated: false,
            on_hover: false,
        }),
    }
}

#[test]
fn luau_entity_references_cache_aliases_and_stage_changes_to_all_existing_keys() {
    let mut guest = script(
        r#"
        local door = entities.door
        local alias = entities["alias"]
        assert(door == alias and entities.unset == nil and entities.asset == nil)
        local previous_transform
        return function(tick, _, _, configured)
            assert(script.door == "game-door" and configured.door == "game-door")
            assert(door.unknown == nil and door.transform.unknown == nil)
            local transform = door.transform
            assert(transform == alias.transform)
            if tick == 1 then
                previous_transform = transform
                assert(transform.translation.x == 1 and transform.scale.z == 1)
                transform.translation = {x = 4, y = 5, z = 6}
                transform.rotation_degrees = {x = 0, y = 45, z = 0}
                transform.scale = {x = 2, y = 3, z = 4}
                assert(alias.transform.translation.z == 6 and alias.transform.scale.y == 3)
                assert(math.abs(alias.transform.rotation_degrees.y - 45) < 0.01)
                local outline = door.outline
                assert(outline == alias.outline and outline.enabled == false and outline.width == 2)
                outline.enabled = true
                outline.width = 3
                outline.red = 0.25
                outline.green = 0.5
                outline.blue = 0.75
                outline.pixelated = true
                outline.on_hover = true
                assert(alias.outline.width == 3)
            else
                assert(door.outline == nil and transform == previous_transform)
            end
            return {}
        end"#,
    )
    .unwrap();
    guest.with_entity_references(|frame| {
        assert_eq!(frame.target_ids(), &["game-door"]);
        assert_eq!(frame.slot("door"), frame.slot("alias"));
        assert_eq!(frame.slot("unset"), None);
        assert_eq!(frame.slot("asset"), None);
        frame.snapshot(0, Some(snapshot(true)), true);
    });
    guest.step_with_speed(1, &[], 1.0).unwrap();
    let changed = guest.with_entity_references(|frame| {
        let mut changes = frame.changes();
        let (slot, before, after) = changes.next().unwrap();
        assert!(changes.next().is_none());
        assert_eq!(slot, 0);
        assert_eq!(before, snapshot(true));
        after
    });
    assert_eq!(changed.translation, [4.0, 5.0, 6.0]);
    assert_eq!(changed.scale, [2.0, 3.0, 4.0]);
    assert_eq!(
        changed.outline,
        Some(OutlineStyle {
            enabled: true,
            width: 3.0,
            color: [0.25, 0.5, 0.75],
            pixelated: true,
            on_hover: true,
        })
    );
    guest.finish_declared_properties(true);
    guest.with_entity_references(|frame| frame.snapshot(0, Some(snapshot(false)), true));
    guest.step_with_speed(2, &[], 1.0).unwrap();
    assert_eq!(
        guest.with_entity_references(|frame| frame.changes().count()),
        0
    );
}

#[test]
fn luau_entity_reference_stages_roll_back_on_trap_invalid_batch_and_host_rejection() {
    let mut guest = script(
        r#"
        local door = entities.door
        return function(tick)
            assert(door.transform.translation.x == 1 and door.outline.width == 2)
            door.outline.width = 5
            if tick == 1 then
                error("deliberate trap")
            elseif tick == 2 then
                return {{1, 0, 0, 0}}
            elseif tick == 3 then
                door.outline.width = 9
            elseif tick == 4 then
                door.transform.translation = {x = 4, y = 5, z = 6}
            else
                assert(door.outline.width == 5)
            end
            return {}
        end"#,
    )
    .unwrap();
    guest.with_entity_references(|frame| frame.snapshot(0, Some(snapshot(true)), false));
    for (tick, message) in [
        (1, "deliberate trap"),
        (2, "cannot move actor 1"),
        (3, "outline width must be"),
        (4, "controlled by another system"),
    ] {
        let error = guest.step(tick, &[]).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
        assert_eq!(
            guest.with_entity_references(|frame| frame.changes().count()),
            0
        );
    }
    guest.step(5, &[]).unwrap();
    assert_eq!(
        guest.with_entity_references(|frame| frame.changes().count()),
        1
    );
    guest.finish_declared_properties(false);
    guest.with_entity_references(|frame| {
        assert_eq!(frame.changes().count(), 0);
        assert_eq!(
            frame.get(0, PropertyKey::OutlineWidth),
            Some(PropertyValue::Number(2.0))
        );
    });
}

#[test]
fn luau_entity_reference_properties_require_a_tick_and_unavailable_targets_cannot_be_read() {
    let Err(error) = script(
        "local door = entities.door; local outline = door.outline; return function() return {} end",
    ) else {
        panic!("referenced properties were readable before the update");
    };
    assert!(
        error
            .to_string()
            .contains("require an attached entity update"),
        "{error}"
    );
    let mut guest = script(
        r#"
        local door = entities.door
        return function(tick)
            assert(door ~= nil and door.outline == nil)
            if tick == 2 then entities.door = nil end
            if tick == 3 then local position = door.transform.translation end
            return {}
        end"#,
    )
    .unwrap();
    guest.step(1, &[]).unwrap();
    assert!(
        guest
            .step(2, &[])
            .unwrap_err()
            .to_string()
            .contains("readonly")
    );
    let error = guest.step(3, &[]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("referenced entity is unavailable"),
        "{error}"
    );
    let mut schema_less = Script::new(
        "schema-less",
        "return function() assert(entities == nil) return {} end",
        Capabilities::default(),
    )
    .unwrap();
    assert!(schema_less.with_entity_references(|frame| frame.target_ids().is_empty()));
    schema_less.step(1, &[]).unwrap();
}

#[test]
fn luau_native_component_lookup_requires_an_update_and_preserves_a_read_only_entity_handle() {
    let Err(error) = script(
        r#"local patrol = entities.door:component("showcase/patrol"); return function() return {} end"#,
    ) else {
        panic!("a native component was resolved outside an update");
    };
    assert!(
        error
            .to_string()
            .contains("require an attached entity update"),
        "{error}"
    );

    let mut guest = script(
        r#"
        local door = entities.door
        return function(tick)
            assert(door == entities.alias and entities.unset == nil)
            assert(door:component("showcase/patrol") == nil)
            for i = 1, 1000 do
                assert(door:component("unknown/component_" .. i) == nil)
            end
            if tick == 2 then door.component = nil end
            if tick == 3 then door:component(7) end
            return {}
        end"#,
    )
    .unwrap();
    guest.with_entity_references(|frame| frame.snapshot(0, Some(snapshot(false)), true));
    guest.step(1, &[]).unwrap();
    for (tick, message) in [
        (2, "entity handle is read-only"),
        (3, "native component ID must be a string"),
    ] {
        let error = guest.step(tick, &[]).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
    guest.step(4, &[]).unwrap();
}

#[test]
fn luau_native_components_share_cached_handles_and_read_staged_fields() {
    let mut guest = script(
        r#"
        local door, alias = entities.door, entities.alias
        local cached
        return function(tick)
            local patrol = door:component("showcase/patrol")
            if tick == 2 then
                assert(patrol == nil and cached.speed == nil)
                cached.speed = 1.0
            else
                assert(type(patrol) == "userdata")
                assert(patrol == alias:component("showcase/patrol"))
                assert(patrol.unknown == nil and patrol.distance == 3)
                assert(patrol.enabled == true and patrol.speed == 1.5)
                if tick == 1 then
                    cached = patrol
                    patrol.enabled = false
                    patrol.speed = 2.5
                    local updated = alias:component("showcase/patrol")
                    assert(updated.enabled == false and updated.speed == 2.5)
                else
                    assert(cached == patrol)
                end
            end
            return {}
        end"#,
    )
    .unwrap();
    guest.with_entity_references(|frame| {
        frame.snapshot(0, Some(snapshot(false)), false);
        frame.configure_native(0, PATROL_FIELDS);
        snapshot_patrol(frame);
    });
    guest.step(1, &[]).unwrap();
    guest.with_entity_references(|frame| {
        assert_eq!(frame.native_get(0, 0), Some(PropertyValue::Bool(false)));
        assert_eq!(frame.native_get(0, 1), Some(PropertyValue::Number(2.5)));
        assert_eq!(frame.native_get(0, 2), Some(PropertyValue::Number(3.0)));
        assert_eq!(
            frame.native_changes().collect::<Vec<_>>(),
            [
                (0, 0, PropertyValue::Bool(false)),
                (0, 1, PropertyValue::Number(2.5)),
            ]
        );
    });
    guest.finish_declared_properties(true);
    guest.with_entity_references(|frame| {
        for field in 0..PATROL_FIELDS.len() {
            frame.snapshot_native(0, field, None);
        }
    });
    let error = guest.step(2, &[]).unwrap_err();
    assert!(error.to_string().contains("unavailable"), "{error}");
    guest.with_entity_references(snapshot_patrol);
    guest.step(3, &[]).unwrap();
}

#[test]
fn luau_native_component_stages_roll_back_on_trap_invalid_assignment_and_host_rejection() {
    let mut guest = script(
        r#"
        local door = entities.door
        return function(tick)
            local patrol = door:component("showcase/patrol")
            assert(patrol.speed == 1.5 and patrol.enabled == true and door.outline.width == 2)
            patrol.enabled = false
            door.outline.width = 3
            if tick == 1 then
                error("deliberate native component trap")
            elseif tick == 2 then
                return {{1, 0, 0, 0}}
            elseif tick == 3 then
                patrol.speed = -1
            elseif tick == 4 then
                patrol.speed = 0 / 0
            elseif tick == 5 then
                patrol.speed = true
            elseif tick == 6 then
                patrol.distance = 1
            elseif tick == 7 then
                patrol.unknown = 1
            elseif tick == 8 then
                patrol.speed = "4"
            else
                patrol.speed = 4
                assert(patrol.speed == 4)
            end
            return {}
        end"#,
    )
    .unwrap();
    guest.with_entity_references(|frame| {
        frame.snapshot(0, Some(snapshot(true)), true);
        frame.configure_native(0, PATROL_FIELDS);
        snapshot_patrol(frame);
    });
    for (tick, message) in [
        (1, "deliberate native component trap"),
        (2, "cannot move actor 1"),
        (3, "invalid value for native component field"),
        (4, "invalid value for native component field"),
        (5, "invalid value for native component field"),
        (6, "read-only"),
        (7, "unknown or unavailable native component field"),
        (8, "expected a property number"),
    ] {
        let error = guest.step(tick, &[]).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
        guest.with_entity_references(|frame| {
            assert_eq!(frame.native_get(0, 0), Some(PropertyValue::Bool(true)));
            assert_eq!(frame.native_get(0, 1), Some(PropertyValue::Number(1.5)));
            assert_eq!(frame.changes().count(), 0);
            assert_eq!(frame.native_changes().count(), 0);
        });
    }
    guest.step(9, &[]).unwrap();
    guest.finish_declared_properties(false);
    guest.with_entity_references(|frame| {
        assert_eq!(frame.native_get(0, 0), Some(PropertyValue::Bool(true)));
        assert_eq!(frame.native_get(0, 1), Some(PropertyValue::Number(1.5)));
        assert_eq!(frame.changes().count(), 0);
        assert_eq!(frame.native_changes().count(), 0);
    });
}

#[test]
fn luau_referenced_animation_reads_text_and_stages_typed_inputs() {
    use zeph_gameplay::properties::{AnimationInputValue, EntityAnimationProperties};

    let mut guest = script(
        r#"
        local door = entities.door
        return function(tick)
            local animator = door:component("zeph/animation-state-machine")
            if tick == 2 then
                assert(animator == nil)
                return {}
            end
            assert(animator.state == "Éveil" and animator.armed == false and animator.speed == 0)
            animator.armed = true
            animator.speed = 2.5
            assert(animator.state == "Éveil" and animator.armed == true and animator.speed == 2.5)
            if tick == 1 then
                animator.state = "Changed"
            end
            return {}
        end"#,
    )
    .unwrap();
    let properties = EntityAnimationProperties::new(
        "Éveil".into(),
        &[
            ("armed".into(), AnimationInputValue::Toggle(false)),
            ("speed".into(), AnimationInputValue::Number(0.0)),
        ]
        .into(),
    );
    guest.with_entity_references(|frame| frame.snapshot_animation(0, Some(&properties)));
    let error = guest.step(1, &[]).unwrap_err();
    assert!(error.to_string().contains("read-only"), "{error}");
    guest.with_entity_references(|frame| frame.snapshot_animation(0, None));
    guest.step(2, &[]).unwrap();
    guest.with_entity_references(|frame| frame.snapshot_animation(0, Some(&properties)));
    guest.step(3, &[]).unwrap();
}
