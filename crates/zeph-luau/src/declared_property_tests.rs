use zeph_gameplay::script_properties::{Field, Instance, Rule, Value};

use super::{Actor, Capabilities, Script};

fn fields() -> Instance {
    let rows = [
        (
            "score",
            Rule::Integer(Some([16_777_217, 16_777_221])),
            Value::Integer(16_777_217),
        ),
        ("rate", Rule::Number(Some([0.0, 3.0])), Value::Number(1.0)),
        ("caption", Rule::String, Value::String("draft".into())),
        ("color", Rule::Vector3, Value::Vector3([1.0, 0.0, 0.0])),
        ("ready", Rule::Bool, Value::Bool(false)),
        ("target", Rule::Entity, Value::Entity(Some("door".into()))),
        ("texture", Rule::Asset, Value::Asset(None)),
        (
            "pickup",
            Rule::Prefab,
            Value::Prefab(Some("health-pickup".into())),
        ),
        ("optional_pickup", Rule::Prefab, Value::Prefab(None)),
        ("get", Rule::Bool, Value::Bool(false)),
        ("end", Rule::String, Value::String("first".into())),
    ];
    let (fields, values): (Vec<_>, Vec<_>) = rows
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
    Instance::new(fields.into(), values).unwrap()
}

const GRANTS: Capabilities = Capabilities {
    read_positions: true,
    move_actors: true,
};
const SELF: Actor = Actor {
    id: 1,
    position: [0.0; 3],
    movable: true,
};

#[test]
fn luau_declared_script_properties_commit_and_rollback_at_the_host_boundary() {
    let source = r#"
        local score = property("zeph/script-properties", "score")
        local rate = property("zeph/script-properties", "rate")
        local caption = property("zeph/script-properties", "caption")
        local color = property("zeph/script-properties", "color")
        local ready = property("zeph/script-properties", "ready")
        local target = property("zeph/script-properties", "target")
        local texture = property("zeph/script-properties", "texture")
        local first
        return function(tick, actors, speed, configured)
            assert(target:get() == "door" and texture:get() == nil)
            if tick == 1 then
                first = configured
                assert(configured.score == 16777217 and score:get() == 16777217)
                assert(configured.rate == 1 and rate:get() == 1)
                score:set(16777219)
                rate:set(2.5)
                caption:set("café")
                color:set({x = 0, y = 1, z = 0.5})
                ready:set(true)
                assert(score:get() == 16777219 and caption:get() == "café")
                assert(color:get().z == 0.5 and ready:get())
                assert(configured.score == 16777217)
            else
                assert(configured == first and configured.score == 16777219)
                assert(configured.caption == "café" and configured.color.z == 0.5)
                assert(configured.ready and rate:get() == 2.5)
                if tick == 2 then
                    caption:set("discard")
                    rate:set(99)
                elseif tick == 3 then
                    assert(caption:get() == "café")
                    target:set("other")
                elseif tick == 4 then
                    score:set(true)
                else
                    configured.rate = 0
                end
            end
            return {}
        end"#;
    let mut guest =
        Script::new_with_declared_properties("declared", source, GRANTS, Some(fields())).unwrap();
    guest.step_with_speed(1, &[SELF], 1.0).unwrap();
    guest.finish_declared_properties(true);
    for (tick, message) in [
        (2, "type or range"),
        (3, "read-only"),
        (4, "declared property type"),
        (5, "readonly"),
    ] {
        let error = guest.step_with_speed(tick, &[SELF], 1.0).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
        guest.finish_declared_properties(false);
    }
}

#[test]
fn luau_declared_script_properties_reject_an_absent_or_wrong_scope() {
    for (component, field, instance) in [
        ("zeph/script-properties", "score", None),
        ("zeph/script-properties", "unknown", Some(fields())),
        ("another/script-properties", "score", Some(fields())),
    ] {
        let source = format!(
            r#"local target = property("{component}", "{field}")
            return function() return {{}} end"#
        );
        let Err(error) =
            Script::new_with_declared_properties("declared", &source, GRANTS, instance)
        else {
            panic!("invalid declared property handle was accepted");
        };
        assert!(
            error.to_string().contains("unknown runtime property"),
            "{error}"
        );
    }
}

#[test]
fn luau_script_dot_properties_work_without_handles_and_refresh_the_existing_callback_table() {
    let source = r#"
        local properties = script
        local first
        return function(tick, actors, speed, configured)
            assert(script == properties and script.target == "door" and script.texture == nil)
            assert(script.pickup == "health-pickup" and script.optional_pickup == nil)
            assert(configured.pickup == script.pickup and configured.optional_pickup == nil)
            if tick == 3 then script.pickup = "other" end
            assert(script.unknown == nil and getmetatable == nil and rawset == nil)
            if tick == 1 then
                first = configured
                assert(configured.score == 16777217 and script.score == configured.score)
                assert(script.rate == 1 and script.caption == "draft")
                script.score = 16777219
                script.rate = 2.5
                script.caption = "café"
                script.color = {x = 0, y = 1, z = 0.5}
                script.ready = true
                script.get = true
                script["end"] = "next"
                assert(script.score == 16777219 and script.caption == "café")
                assert(script.color.z == 0.5 and script.ready and script.get and script["end"] == "next")
                assert(configured.score == 16777217 and configured.caption == "draft")
            else
                assert(configured == first and configured.score == 16777219 and configured.caption == "café")
                assert(configured.color.z == 0.5 and configured.get and configured["end"] == "next")
                assert(script.score == configured.score and script.rate == configured.rate)
            end
            return {}
        end"#;
    let mut guest =
        Script::new_with_declared_properties("declared", source, GRANTS, Some(fields())).unwrap();
    assert!(!guest.uses_entity_properties());
    guest.step_with_speed(1, &[SELF], 1.0).unwrap();
    guest.finish_declared_properties(true);
    guest.step_with_speed(2, &[SELF], 1.0).unwrap();
    guest.finish_declared_properties(true);
    let error = guest.step_with_speed(3, &[SELF], 1.0).unwrap_err();
    assert!(error.to_string().contains("read-only"), "{error}");
}

#[test]
fn luau_script_dot_properties_share_handles_and_discard_traps_and_rejected_batches() {
    let source = r#"
        local caption = property("zeph/script-properties", "caption")
        return function(tick, actors, speed, configured)
            assert(script.caption == "draft" and caption:get() == "draft" and configured.caption == "draft")
            script.caption = "pending"
            assert(caption:get() == "pending")
            caption:set("pending from handle")
            assert(script.caption == "pending from handle")
            if tick == 1 then
                error("deliberate trap")
            elseif tick == 2 then
                return {{2, 0, 0, 0}}
            elseif tick == 3 then
                script.score = true
            elseif tick == 4 then
                script.rate = 99
            elseif tick == 5 then
                script.target = "elsewhere"
            else
                script.missing = false
            end
            return {}
        end"#;
    let mut guest =
        Script::new_with_declared_properties("declared", source, GRANTS, Some(fields())).unwrap();
    for (tick, message) in [
        (1, "deliberate trap"),
        (2, "cannot move actor 2"),
        (3, "declared property type"),
        (4, "type or range"),
        (5, "read-only"),
        (6, "unknown declared script property"),
    ] {
        let error = guest.step_with_speed(tick, &[SELF], 1.0).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
        guest.finish_declared_properties(true);
    }
}

#[test]
fn luau_script_dot_properties_require_declared_fields_and_an_active_update() {
    for access in ["local caption = script.caption", "script.caption = 'early'"] {
        let source = format!("{access}\nreturn function() return {{}} end");
        let Err(error) =
            Script::new_with_declared_properties("declared", &source, GRANTS, Some(fields()))
        else {
            panic!("declared property accessed while binding");
        };
        assert!(
            error
                .to_string()
                .contains("require an attached entity update"),
            "{error}"
        );
    }
    let legacy = "return function(_, _, _, configured) assert(script == nil and configured.rate == 1) return {} end";
    let mut guest = Script::new_with_properties(
        "legacy",
        legacy,
        GRANTS,
        Some(&[("rate".into(), Value::Number(1.0))]),
    )
    .unwrap();
    guest.step_with_speed(1, &[SELF], 1.0).unwrap();
    let mut guest = Script::new(
        "schema-less",
        "return function() assert(script == nil) return {} end",
        GRANTS,
    )
    .unwrap();
    guest.step(1, &[SELF]).unwrap();
    let mut guest = Script::new_with_declared_properties(
        "empty declarations",
        "return function(_, _, _, configured) assert(script == nil and type(configured) == 'table') return {} end",
        GRANTS,
        Some(Instance::new(Vec::new().into(), Vec::new()).unwrap()),
    )
    .unwrap();
    guest.step_with_speed(1, &[SELF], 1.0).unwrap();
}
