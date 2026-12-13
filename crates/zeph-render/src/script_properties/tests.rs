use serde_json::json;

use super::*;
use crate::components::{ComponentSet, LUAU_SCRIPT_ID, WASM_SCRIPT_ID};

#[test]
fn rust_script_override_bounds_round_trip_with_one_open_end() -> Result<()> {
    let fields = ScriptProperties::parse_rust(
        r#"//@property {"name":"floor","default":1,"min":0}
//@property {"name":"ceiling","default":1,"max":5}"#,
    )?;
    assert_eq!(fields.fields()[0].range, Some([0.0, f32::MAX]));
    assert_eq!(fields.fields()[1].range, Some([f32::MIN, 5.0]));
    assert_eq!(
        ScriptProperties::decode_rust(&fields.encode_rust()?)?,
        fields
    );
    let beyond = f64::from(f32::MAX).next_up().next_up();
    for outside in [
        beyond,
        -beyond,
        3.4028235e38_f64,
        -3.4028235e38_f64,
        1e40_f64,
    ] {
        assert!(number(&json!(outside)).is_err());
    }
    Ok(())
}

#[test]
fn script_prefab_property_schemas_keep_project_keys_distinct_from_asset_and_entity_ids()
-> Result<()> {
    let declaration = r#"@property {"name":"pickup","type":"prefab","default":null}"#;
    let schema = ScriptProperties::parse(&format!("--{declaration}"))?;
    let rust = ScriptProperties::parse_rust(&format!("//{declaration}"))?;
    assert_eq!(schema, ScriptProperties::decode_rust(&rust.encode_rust()?)?);
    let field = &schema.fields()[0];
    assert_eq!(field.kind, ScriptPropertyKind::Prefab);
    assert_eq!(
        field.default,
        ComponentValue::Script(ScriptValue::Prefab(None))
    );
    assert!(!field.runtime_writable());
    let value = json!({"type":"prefab","value":"health-pickup"});
    let decoded = decode_value(&value)?;
    assert_eq!(
        decoded,
        ComponentValue::Script(ScriptValue::Prefab(Some("health-pickup".into())))
    );
    assert!(field.accepts(&decoded));
    assert!(
        !field.accepts(&ComponentValue::Script(ScriptValue::Entity(Some(
            "health-pickup".into()
        ))))
    );
    for invalid in [
        json!({"type":"prefab","value":"prefab/pickup"}),
        json!({"type":"prefab"}),
        json!({"type":"prefab","value":""}),
    ] {
        assert!(decode_value(&invalid).is_err(), "{invalid}");
    }
    let nonnull = declaration.replace("null", "\"health-pickup\"");
    assert!(ScriptProperties::parse(&format!("--{nonnull}")).is_err());
    Ok(())
}

#[test]
fn property_help_uses_adjacent_documentation_and_survives_plugin_packaging() -> Result<()> {
    let declarations = r#"/// Speed across the floor.
//@property {"name":"speed","default":1}
/// Earlier description.
//@property {"name":"light","default":true,"description":"Turn on the light."}
/// Detached documentation.

//@property {"name":"count","default":0}"#;
    let rust = ScriptProperties::parse_rust(declarations)?;
    let luau = ScriptProperties::parse(&declarations.replace("///", "---").replace("//@", "--@"))?;
    assert_eq!(rust, luau);
    assert_eq!(
        rust.fields()[0].description.as_deref(),
        Some("Speed across the floor.")
    );
    assert_eq!(
        rust.fields()[1].description.as_deref(),
        Some("Turn on the light.")
    );
    assert_eq!(rust.fields()[2].description, None);
    assert_eq!(ScriptProperties::decode_rust(&rust.encode_rust()?)?, rust);
    Ok(())
}

#[test]
fn luau_script_property_declarations_are_ordered_and_checked() -> Result<()> {
    let text = concat!(
        "--!strict\r\n",
        "--[This is a regular single-line comment]\r\n",
        "--[=[ A license comment\r\n",
        "--@property ignored\r\n",
        "]=]\r\n",
        "--[[ Another license comment ]]\r\n",
        "--@property {\"name\":\"rate\",\"label\":\"Cycle rate\",\"default\":1,\"min\":0.1}\r\n",
        "--@property {\"name\":\"reverse\",\"default\":false}\r\n",
        "\nreturn function() return {} end\n",
        "--@property this is an ordinary comment after code\n",
    );
    let schema = ScriptProperties::parse(text)?;
    let [rate, reverse] = schema.fields() else {
        panic!("expected two declared fields")
    };
    assert_eq!(rate.name, "rate");
    assert_eq!(rate.label, "Cycle rate");
    assert_eq!(rate.default, ComponentValue::Number(1.0));
    assert!(!rate.accepts(&ComponentValue::Number(0.0)));
    assert_eq!(reverse.default, ComponentValue::Bool(false));
    for bad in [
        r#"{"name":"only","default":"text"}"#,
        r#"{"name":"wrong-name","default":1}"#,
        r#"{"name":"toggle","default":true,"max":1}"#,
        r#"{"name":"too_fast","default":3,"max":2}"#,
        r#"{"name":"unbounded","default":1e40}"#,
        r#"{"name":"backwards","default":2,"min":3,"max":1}"#,
        r#"{"name":"rate","default":1,"renamed_by_accident":false}"#,
    ] {
        let error = ScriptProperties::parse(&format!("--!strict\n--@property {bad}")).unwrap_err();
        assert!(error.to_string().contains("line 2"), "{error:#}");
    }
    let duplicate = concat!(
        r#"--@property {"name":"same","default":true}"#,
        "\n",
        r#"--@property {"name":"same","default":false}"#,
    );
    assert!(format!("{:#}", ScriptProperties::parse(duplicate).unwrap_err()).contains("duplicate"));
    assert!(
        ScriptProperties::parse("return function() end")?
            .fields()
            .is_empty()
    );
    assert!(
        ScriptProperties::parse("--[[\n--@property malformed\n]]")?
            .fields()
            .is_empty()
    );
    Ok(())
}

#[test]
fn luau_script_property_overrides_are_typed_and_scoped_to_the_asset() -> Result<()> {
    let first = AssetId::parse("script/motion")?;
    let second = AssetId::parse("script/other/motion")?;
    let key = override_key(&first, "rate");
    let mut set = ComponentSet::default();
    set.set_present(LUAU_SCRIPT_ID, true)?;
    set.set_field(LUAU_SCRIPT_ID, &key, Some(ComponentValue::Number(3.0)))?;
    assert!(
        set.set_field(
            LUAU_SCRIPT_ID,
            &key,
            Some(ComponentValue::Reference("wrong".into()))
        )
        .is_err()
    );
    assert!(
        set.set_field(LUAU_SCRIPT_ID, &key, Some(ComponentValue::Number(f32::NAN)))
            .is_err()
    );
    let record = set.get(LUAU_SCRIPT_ID).unwrap();
    let schema = ScriptProperties::parse(r#"--@property {"name":"rate","default":1,"max":4}"#)?;
    let rate = &schema.fields()[0];
    assert_eq!(rate.value(&first, record), ComponentValue::Number(3.0));
    assert_eq!(rate.value(&second, record), ComponentValue::Number(1.0));
    let edited = ScriptProperties::parse(r#"--@property {"name":"rate","default":2,"max":2}"#)?;
    assert_eq!(
        edited.fields()[0].value(&first, record),
        ComponentValue::Number(2.0)
    );
    assert_eq!(record.fields()[&key], json!(3.0));
    set.set_field(LUAU_SCRIPT_ID, &key, None)?;
    assert!(set.get(LUAU_SCRIPT_ID).unwrap().fields().is_empty());
    Ok(())
}

#[test]
fn typed_script_properties_validate_defaults_and_round_trip_compiled_schema() -> Result<()> {
    let schema = ScriptProperties::parse_rust(concat!(
        "\u{feff}#!/usr/bin/env rust\n",
        "/* header /* nested */\n//@property ignored\n*/\n",
        r#"//@property {"name":"count","type":"integer_slider","default":16777217,"min":16777216,"max":16777218}"#,
        "\n",
        r#"//@property {"name":"name","type":"string","default":"Lumière 🌊"}"#,
        "\n",
        r#"//@property {"name":"offset","type":"vector3","default":[0.5,-1,2.25]}"#,
        "\n#![no_std]\n//@property ignored\n",
    ))?;
    let schema = ScriptProperties::decode_rust(&schema.encode_rust()?)?;
    let [count, name, offset] = schema.fields() else {
        panic!("expected all three fields");
    };
    assert_eq!(
        count.default,
        ComponentValue::Script(ScriptValue::Integer(16_777_217))
    );
    assert_eq!(
        name.default,
        ComponentValue::Script(ScriptValue::String("Lumière 🌊".into()))
    );
    assert_eq!(
        offset.default,
        ComponentValue::Script(ScriptValue::Vector3([0.5, -1.0, 2.25]))
    );
    assert_eq!(count.integer_range, Some([16_777_216, 16_777_218]));
    for bad in [
        r#"{"name":"bad","type":"integer","default":1.5}"#,
        r#"{"name":"bad","type":"integer_slider","default":1,"min":1,"max":1}"#,
        r#"{"name":"bad","type":"number_slider","default":1,"min":0}"#,
        r#"{"name":"bad","type":"vector3","default":[0,0]}"#,
        r#"{"name":"bad","type":"string","default":"line\n\n"}"#,
    ] {
        assert!(ScriptProperties::parse_rust(&format!("//@property {bad}")).is_err());
    }

    let asset = AssetId::parse("plugin/motion")?;
    let mut components = ComponentSet::default();
    components.set_present(WASM_SCRIPT_ID, true)?;
    let key = override_key(&asset, &count.name);
    components.set_field(
        WASM_SCRIPT_ID,
        &key,
        Some(ComponentValue::Script(ScriptValue::Integer(16_777_218))),
    )?;
    assert_eq!(
        count.value(&asset, components.get(WASM_SCRIPT_ID).unwrap()),
        ComponentValue::Script(ScriptValue::Integer(16_777_218))
    );
    assert!(
        components
            .set_field(
                WASM_SCRIPT_ID,
                "script_property/script/motion/count",
                Some(count.default.clone())
            )
            .is_err()
    );
    Ok(())
}

#[test]
fn entity_script_property_has_a_null_default_and_distinct_named_values() -> Result<()> {
    let directive = r#"@property {"name":"target","type":"entity","default":null}"#;
    let luau = ScriptProperties::parse(&format!("--{directive}"))?;
    let rust = ScriptProperties::parse_rust(&format!("//{directive}"))?;
    assert_eq!(luau, rust);
    assert_eq!(rust, ScriptProperties::decode_rust(&rust.encode_rust()?)?);
    let field = &rust.fields()[0];
    assert_eq!(field.kind, ScriptPropertyKind::Entity);
    assert_eq!(
        field.default,
        ComponentValue::Script(ScriptValue::Entity(None))
    );
    assert!(!field.accepts(&ComponentValue::Script(ScriptValue::String(
        "target-id".into()
    ))));

    let asset = AssetId::parse("plugin/controls/test")?;
    let mut components = ComponentSet::default();
    components.set_present(WASM_SCRIPT_ID, true)?;
    let key = override_key(&asset, &field.name);
    assert_eq!(split_override_key(&key), Some((asset.as_str(), "target")));
    assert_eq!(
        field.value(&asset, components.get(WASM_SCRIPT_ID).unwrap()),
        field.default
    );
    for id in [Some("target-id"), Some("nested/prefab/target-id"), None] {
        let json = json!({"type":"entity", "value":id});
        let value = decode_value(&json)?;
        assert_eq!(
            value,
            ComponentValue::Script(ScriptValue::Entity(id.map(str::to_owned)))
        );
        assert!(field.accepts(&value));
        components.set_field(WASM_SCRIPT_ID, &key, Some(value.clone()))?;
        let record = components.get(WASM_SCRIPT_ID).unwrap();
        assert_eq!(record.fields()[&key], json);
        assert_eq!(field.value(&asset, record), value);
    }
    Ok(())
}

#[test]
fn entity_script_property_rejects_malformed_declarations_and_values() {
    for declaration in [
        json!({"name":"target", "type":"entity", "default":"target-id"}),
        json!({"name":"target", "type":"entity", "default":false}),
        json!({"name":"target", "type":"entity"}),
        json!({"name":"target", "type":"entity", "default":null, "min":0}),
    ] {
        assert!(ScriptProperties::parse(&format!("--@property {declaration}")).is_err());
        let bytes = serde_json::to_vec(&[declaration]).unwrap();
        assert!(ScriptProperties::decode_rust(&bytes).is_err());
    }
    for value in [
        json!({"type":"entity"}),
        json!({"type":"entity", "value":false}),
        json!({"type":"entity", "value":""}),
        json!({"type":"entity", "value":"Target"}),
        json!({"type":"entity", "value":"/target"}),
        json!({"type":"entity", "value":"nested//target"}),
        json!({"type":"entity", "value":"nested/../target"}),
        json!({"type":"entity", "value":"a".repeat(65)}),
        json!({"type":"entity", "value":"target", "extra":0}),
    ] {
        assert!(decode_value(&value).is_err(), "{value}");
    }
}

#[test]
fn typed_asset_script_properties_preserve_namespace_and_optional_overrides() -> Result<()> {
    let mut components = ComponentSet::default();
    components.set_present(WASM_SCRIPT_ID, true)?;
    let source = AssetId::parse("plugin/door")?;
    let key = override_key(&source, "render_asset");
    for (kind, token, id) in [
        (ScriptAssetKind::Mesh, "mesh", "mesh/lab/door"),
        (ScriptAssetKind::Texture, "texture", "texture/lab/door"),
        (ScriptAssetKind::Animation, "animation", "anim/lab/door"),
        (
            ScriptAssetKind::Environment,
            "environment",
            "environment/lab/door",
        ),
        (ScriptAssetKind::Font, "font", "font/lab/door"),
        (ScriptAssetKind::Audio, "audio", "audio/lab/door"),
    ] {
        let directive = format!(
            r#"@property {{"name":"render_asset","type":"asset","asset_kind":"{token}","default":null}}"#
        );
        let luau = ScriptProperties::parse(&format!("--{directive}"))?;
        let rust = ScriptProperties::parse_rust(&format!("//{directive}"))?;
        assert_eq!(luau, rust);
        let packed = rust.encode_rust()?;
        assert_eq!(
            serde_json::from_slice::<Value>(&packed)?[0]["asset_kind"],
            token
        );
        assert_eq!(ScriptProperties::decode_rust(&packed)?, rust);
        let field = &rust.fields()[0];
        assert_eq!(field.kind, ScriptPropertyKind::Asset);
        assert_eq!(field.asset_kind, Some(kind));
        assert_eq!(
            field.default,
            ComponentValue::Script(ScriptValue::Asset(None))
        );
        assert_eq!(ScriptAssetKind::of(&AssetId::parse(id)?), Some(kind));
        assert!(!field.accepts(&ComponentValue::Script(ScriptValue::String(id.into()))));
        for id in [Some(id), None] {
            let json = json!({"type":"asset", "value":id});
            let value = decode_value(&json)?;
            assert_eq!(
                value,
                ComponentValue::Script(ScriptValue::Asset(id.map(AssetId::parse).transpose()?))
            );
            assert!(field.accepts(&value));
            components.set_field(WASM_SCRIPT_ID, &key, Some(value.clone()))?;
            let record = components.get(WASM_SCRIPT_ID).unwrap();
            assert_eq!(record.fields()[&key], json);
            assert_eq!(field.value(&source, record), value);
        }
    }

    let mesh = ScriptProperties::parse_rust(
        r#"//@property {"name":"render_asset","type":"asset","asset_kind":"mesh","default":null}"#,
    )?;
    let field = &mesh.fields()[0];
    let stale = decode_value(&json!({"type":"asset","value":"texture/lab/door"}))?;
    assert!(!field.accepts(&stale));
    components.set_field(WASM_SCRIPT_ID, &key, Some(stale))?;
    let record = components.get(WASM_SCRIPT_ID).unwrap();
    assert_eq!(field.value(&source, record), field.default);
    assert_eq!(record.fields()[&key]["value"], "texture/lab/door");
    Ok(())
}

#[test]
fn typed_asset_script_properties_reject_invalid_declarations_and_values() -> Result<()> {
    for declaration in [
        json!({"name":"asset", "type":"asset", "default":null}),
        json!({"name":"asset", "type":"asset", "asset_kind":"shader", "default":null}),
        json!({"name":"asset", "type":"asset", "asset_kind":null, "default":null}),
        json!({"name":"asset", "type":"asset", "asset_kind":"mesh"}),
        json!({"name":"asset", "type":"asset", "asset_kind":"mesh", "default":"mesh/door"}),
        json!({"name":"asset", "type":"asset", "asset_kind":"mesh", "default":null, "min":0}),
        json!({"name":"asset", "type":"vector3", "asset_kind":"mesh", "default":[0,0,0]}),
        json!({"name":"asset", "asset_kind":null, "default":1}),
    ] {
        assert!(
            ScriptProperties::parse(&format!("--@property {declaration}")).is_err(),
            "{declaration}"
        );
        let bytes = serde_json::to_vec(&[&declaration])?;
        assert!(
            ScriptProperties::decode_rust(&bytes).is_err(),
            "{declaration}"
        );
    }
    for value in [
        json!({"type":"asset"}),
        json!({"type":"asset", "value":false}),
        json!({"type":"asset", "value":"door"}),
        json!({"type":"asset", "value":"mesh"}),
        json!({"type":"asset", "value":"mesh/"}),
        json!({"type":"asset", "value":"mesh/../door"}),
        json!({"type":"asset", "value":"mesh/door.zasset"}),
        json!({"type":"asset", "value":"animation/door"}),
        json!({"type":"asset", "value":"script/door"}),
        json!({"type":"asset", "value":"mesh/door", "extra":0}),
    ] {
        assert!(decode_value(&value).is_err(), "{value}");
    }
    Ok(())
}
