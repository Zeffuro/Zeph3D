use super::*;
use zeph_render::components::ComponentValue;
use zeph_render::script_properties::{ScriptAssetKind, ScriptValue};

#[test]
fn script_insert_property_preserves_source_and_uses_runtime_rules() -> Result<()> {
    let mut dialog = Dialog::new(1, false);
    dialog.property.name = "reverse".into();
    dialog.property.label = "Reverse movement".into();
    dialog.property.kind = PropertyKind::Toggle;
    let original = "--!strict\r\n-- Keep this comment\r\nreturn function() return {} end\r\n";
    let (offset, line) = dialog.proposal(original)?;
    let mut source = original.to_owned();
    source.insert_str(offset, &line);
    assert!(source.starts_with("--!strict\r\n--@property "));
    assert!(line.ends_with("\r\n"));
    let schema = ScriptProperties::parse(&source)?;
    assert_eq!(schema.fields()[0].label, "Reverse movement");
    assert_eq!(schema.fields()[0].default, ComponentValue::Bool(false));
    assert!(
        dialog
            .proposal(&source)
            .unwrap_err()
            .to_string()
            .contains("Script properties")
    );

    dialog.property.kind = PropertyKind::Number;
    dialog.property.number = "4".into();
    dialog.property.maximum = "3".into();
    assert!(format!("{:#}", dialog.proposal(original).unwrap_err()).contains("outside its bounds"));
    Ok(())
}

#[test]
#[cfg(feature = "luau")]
fn script_insert_hooks_match_existing_runtime_signatures() -> Result<()> {
    let mut dialog = Dialog::new(1, false);
    dialog.action = Action::EntityUpdate;
    let original = "--!strict\n--[=[ multiline\ncomment ]=]\n--@property {\"name\":\"end\",\"default\":true}\n";
    let (offset, snippet) = dialog.proposal(original)?;
    assert_eq!(offset, original.len());
    assert!(snippet.contains("settings: Settings"));
    assert!(snippet.contains("[\"end\"]: boolean"));
    zeph_luau::authoring::check_syntax(&format!("{original}{snippet}"))?;

    assert!(dialog.proposal("return function() return {} end").is_err());
    assert!(dialog.proposal("--[[ unfinished").is_err());
    dialog.action = Action::SceneUpdate;
    assert!(dialog.proposal(original).is_err());
    let (_, snippet) = dialog.proposal("-- scene script")?;
    assert!(snippet.contains("function(tick: number, actors: {Actor})"));
    Ok(())
}

#[cfg(feature = "wasm")]
#[test]
fn script_insert_rust_helpers_extend_the_supported_module() -> Result<()> {
    let mut dialog = Dialog::new(1, true);
    dialog.action = Action::RustUpdate;
    let original = "// New module\r\n";
    let (offset, template) = dialog.proposal(original)?;
    assert_eq!(offset, original.len());
    assert!(template.contains("fn update(tick: u64)"));
    assert!(dialog.proposal(&template).is_err());
    dialog.action = Action::RustPosition;
    let (_, helper) = dialog.proposal(&template)?;
    assert!(helper.contains("position(1, 2)"));
    assert!(dialog.proposal(&format!("{template}{helper}")).is_err());
    dialog.action = Action::RustMove;
    assert!(dialog.proposal("fn unrelated() {}").is_err());
    assert!(
        dialog
            .proposal(&template)?
            .1
            .contains("move_actor(1, x, y, z)")
    );
    Ok(())
}

#[test]
fn script_insert_supports_each_typed_property_in_luau_and_rust() -> Result<()> {
    for rust in [false, true] {
        let original = if rust {
            "\u{feff}#!/usr/bin/env rust-script\r\n#![no_std]\r\n"
        } else {
            "--!strict\r\nreturn function() return {} end\r\n"
        };
        let mut dialog = Dialog::new(1, rust);
        dialog.property.name = "example".into();
        dialog.property.text = "café \"quoted\"".into();
        dialog.property.vector = ["1.25".into(), "0".into(), "-2".into()];
        dialog.property.minimum = "-4".into();
        dialog.property.maximum = "4".into();
        for kind in [
            PropertyKind::Number,
            PropertyKind::Toggle,
            PropertyKind::Integer,
            PropertyKind::IntegerSlider,
            PropertyKind::NumberSlider,
            PropertyKind::String,
            PropertyKind::Vector3,
            PropertyKind::Entity,
            PropertyKind::Asset,
        ] {
            dialog.property.kind = kind;
            dialog.property.number = match kind {
                PropertyKind::Number | PropertyKind::NumberSlider => "1.25",
                _ => "1",
            }
            .into();
            let (offset, line) = dialog.proposal(original)?;
            assert!(line.starts_with(if rust { "//@property " } else { "--@property " }));
            assert!(line.ends_with("\r\n"));
            let mut source = original.to_owned();
            source.insert_str(offset, &line);
            assert_eq!(
                format!("{}{}", &source[..offset], &source[offset + line.len()..]),
                original
            );
            let properties = if rust {
                ScriptProperties::parse_rust(&source)?
            } else {
                ScriptProperties::parse(&source)?
            };
            assert_eq!(properties.fields()[0].kind, kind);
            assert_eq!(properties.fields()[0].name, "example");
            if kind == PropertyKind::Asset {
                assert_eq!(
                    properties.fields()[0].asset_kind,
                    Some(ScriptAssetKind::Mesh)
                );
                assert_eq!(
                    properties.fields()[0].default,
                    ComponentValue::Script(ScriptValue::Asset(None))
                );
            }
        }
        dialog.property.asset_kind = ScriptAssetKind::Audio;
        assert!(
            dialog
                .proposal(original)?
                .1
                .contains(r#""asset_kind":"audio""#)
        );
    }
    Ok(())
}

#[test]
fn script_insert_rejects_bad_sliders_integers_and_strings() {
    let mut dialog = Dialog::new(1, true);
    dialog.property.name = "example".into();
    dialog.property.kind = PropertyKind::IntegerSlider;
    assert!(dialog.proposal("#![no_std]\n").is_err());
    dialog.property.minimum = "1".into();
    dialog.property.maximum = "1".into();
    assert!(dialog.proposal("#![no_std]\n").is_err());
    dialog.property.maximum = "2".into();
    assert!(dialog.proposal("#![no_std]\n").is_ok());
    dialog.property.kind = PropertyKind::Integer;
    dialog.property.number = "2147483648".into();
    assert!(dialog.proposal("#![no_std]\n").is_err());
    dialog.property.kind = PropertyKind::String;
    dialog.property.text = "line\tbreak".into();
    assert!(dialog.proposal("#![no_std]\n").is_err());
}

#[cfg(feature = "luau")]
#[test]
fn script_insert_luau_hook_uses_string_vector_and_entity_shapes() -> Result<()> {
    let original = concat!(
        "--@property {\"name\":\"caption\",\"type\":\"string\",\"default\":\"Text\"}\n",
        "--@property {\"name\":\"offset\",\"type\":\"vector3\",\"default\":[1,2,3]}\n",
        "--@property {\"name\":\"target\",\"type\":\"entity\",\"default\":null}\n",
        "--@property {\"name\":\"image\",\"type\":\"asset\",\"asset_kind\":\"texture\",\"default\":null}\n",
    );
    let mut dialog = Dialog::new(1, false);
    dialog.action = Action::EntityUpdate;
    let (_, generated) = dialog.proposal(original)?;
    assert!(generated.contains("[\"caption\"]: string"));
    assert!(generated.contains("[\"offset\"]: { x: number, y: number, z: number }"));
    assert!(generated.contains("[\"target\"]: string?"));
    assert!(generated.contains("[\"image\"]: string?"));
    zeph_luau::authoring::check_syntax(&format!("{original}{generated}"))?;
    Ok(())
}

#[test]
fn script_insert_rust_property_reader_uses_the_declared_type_and_prevents_duplicates() -> Result<()>
{
    let mut dialog = Dialog::new(1, true);
    dialog.action = Action::RustReadProperty;
    dialog.property_to_read = "caption".into();
    let original = concat!(
        "//@property {\"name\":\"caption\",\"type\":\"string\",\"default\":\"Text\"}\r\n",
        "//@property {\"name\":\"target\",\"type\":\"entity\",\"default\":null}\r\n",
        "//@property {\"name\":\"image\",\"type\":\"asset\",\"asset_kind\":\"texture\",\"default\":null}\r\n",
        "#![no_std]\r\n",
        "// fn read_caption() belongs to an example\r\n",
    );
    let (offset, snippet) = dialog.proposal(original)?;
    assert_eq!(offset, original.len());
    assert!(snippet.contains("fn read_caption(buffer: &mut [u8; 1024]) -> Option<&str>"));
    assert!(snippet.contains("wasm_import_module = \"zeph_properties_v1\""));
    assert!(snippet.contains("property_string"));
    assert!(snippet.contains("b\"caption\""));
    assert!(snippet.lines().count() > 5);
    assert!(!snippet.replace("\r\n", "").contains('\n'));
    assert!(dialog.proposal(&format!("{original}{snippet}")).is_err());
    assert!(
        dialog
            .proposal(&format!("{original}fn /* name */ r#read_caption() {{}}"))
            .is_err()
    );
    dialog.property_to_read = "target".into();
    let (_, snippet) = dialog.proposal(original)?;
    assert!(snippet.contains("fn read_target(buffer: &mut [u8; 64]) -> Option<&str>"));
    assert!(snippet.contains("property_entity(NAME.as_ptr()"));
    assert!(snippet.contains("if len == 0 {\r\n        return None;"));
    dialog.property_to_read = "image".into();
    let (_, snippet) = dialog.proposal(original)?;
    assert!(snippet.contains("fn read_image(buffer: &mut [u8; 255]) -> Option<&str>"));
    assert!(snippet.contains("property_asset(NAME.as_ptr()"));
    assert!(snippet.contains("if len == 0 {\r\n        return None;"));
    dialog.property_to_read = "missing".into();
    assert!(dialog.proposal(original).is_err());
    Ok(())
}

#[cfg(feature = "wasm")]
#[test]
fn script_insert_rust_input_actions_preserves_the_starter_and_rejects_duplicates() -> Result<()> {
    let mut dialog = Dialog::new(1, true);
    dialog.action = Action::RustInputActions;
    let original = crate::editor::project_rust::SCRIPT_TEMPLATE;
    assert!(!original.contains("zeph_input_v1"));
    let original = original.replace('\n', "\r\n");
    let (offset, helper) = dialog.proposal(&original)?;
    assert_eq!(offset, original.len());
    assert!(helper.contains("pub fn action(player: u32, name: &str) -> ActionState"));
    assert!(helper.contains("wasm_import_module = \"zeph_input_v1\""));
    assert!(!helper.replace("\r\n", "").contains('\n'));
    assert!(dialog.proposal(&format!("{original}{helper}")).is_err());
    assert!(dialog.proposal("pub mod /* existing */ r#input;").is_err());
    assert!(dialog.proposal("// pub mod input {}").is_ok());
    let oversized = " ".repeat(zeph_asset::MAX_SCRIPT_SOURCE_BYTES);
    assert!(
        dialog
            .proposal(&oversized)
            .unwrap_err()
            .to_string()
            .contains("source limit")
    );
    Ok(())
}
