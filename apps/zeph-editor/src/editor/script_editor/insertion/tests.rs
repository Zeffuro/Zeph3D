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

#[test]
fn script_insert_rust_outline_preserves_crlf_and_rejects_duplicate_modules() -> Result<()> {
    let mut dialog = Dialog::new(1, true);
    dialog.action = Action::RustOutline;
    let original = "#![no_std]\r\n// An outline helper can be inserted here.\r\n";
    let (offset, helper) = dialog.proposal(original)?;
    assert_eq!(offset, original.len());
    assert!(helper.contains("pub fn get() -> Option<Style>"));
    assert!(helper.contains("pub fn set(style: Style) -> bool"));
    assert!(!helper.replace("\r\n", "").contains('\n'));
    assert!(dialog.proposal(&format!("{original}{helper}")).is_err());
    assert!(
        dialog
            .proposal("pub mod /* existing */ r#outline;")
            .is_err()
    );
    Ok(())
}

#[test]
fn script_insert_rust_entity_properties_uses_the_opt_in_abi() -> Result<()> {
    let mut dialog = Dialog::new(1, true);
    dialog.action = Action::RustEntityProperties;
    let original = "#![no_std]\r\n";
    let (offset, helper) = dialog.proposal(original)?;
    assert_eq!(offset, original.len());
    assert!(helper.contains("wasm_import_module = \"zeph_entity_properties_v1\""));
    assert!(helper.contains("pub fn get(component: &str, field: &str) -> Option<Value>"));
    assert!(helper.contains("pub fn set(component: &str, field: &str, value: Value) -> bool"));
    assert!(helper.contains("pub fn get(field: &str) -> Option<Value>"));
    assert!(helper.contains("pub fn set(field: &str, value: Value) -> bool"));
    assert!(helper.contains("pub fn get_text<'a>(field: &str, output: &'a mut [u8])"));
    assert!(helper.contains("pub fn set_text(field: &str, value: &str) -> bool"));
    assert!(!helper.replace("\r\n", "").contains('\n'));
    assert!(dialog.proposal(&format!("{original}{helper}")).is_err());
    assert!(
        dialog
            .proposal("pub mod /* existing */ r#entity_properties;")
            .is_err()
    );
    Ok(())
}

#[test]
#[cfg(feature = "wasm")]
fn script_insert_upgrades_legacy_entity_properties() -> Result<()> {
    let mut dialog = Dialog::new(1, true);
    dialog.action = Action::RustEntityProperties;
    let previous = include_str!("rust_entity_properties.rs").replace('\n', "\r\n");
    let (offset, short) = dialog.proposal(&previous)?;
    assert_eq!(offset, previous.len());
    assert!(short.contains("pub mod props {"));
    assert!(!short.contains("wasm_import_module"));
    assert!(!short.replace("\r\n", "").contains('\n'));
    assert!(dialog.proposal(&format!("{previous}{short}")).is_err());
    let nested = format!("mod nested {{\r\n{previous}}}\r\n");
    assert!(dialog.proposal(&nested).is_err());
    assert!(
        dialog
            .proposal(&format!("mod entity_properties {{}}\r\n{nested}"))
            .is_err()
    );

    let (_, entity) = dialog.proposal("pub mod /* custom */ r#props;")?;
    assert!(entity.contains("pub mod entity_properties {"));
    assert!(!entity.contains("pub mod props {"));
    Ok(())
}

#[test]
fn script_insert_rust_entity_references_uses_typed_numeric_handles() -> Result<()> {
    let mut dialog = Dialog::new(1, true);
    dialog.action = Action::RustEntityReferences;
    let original = "#![no_std]\r\n";
    let (offset, helper) = dialog.proposal(original)?;
    assert_eq!(offset, original.len());
    assert!(helper.contains("wasm_import_module = \"zeph_entity_refs_v1\""));
    assert!(helper.contains("pub fn get(field: &str) -> Option<Entity>"));
    assert!(helper.contains("pub fn set_translation(self, value: [f32; 3]) -> bool"));
    assert!(helper.contains("pub fn set_outline_width(self, value: f32) -> bool"));
    assert!(
        helper
            .contains("pub fn field(self, component: &str, field: &str) -> Option<ComponentField>")
    );
    assert!(helper.contains("pub fn boolean(self) -> Option<bool>"));
    assert!(helper.contains("pub fn set_number(self, value: f32) -> bool"));
    assert!(helper.contains("pub fn vector3(self) -> Option<[f32; 3]>"));
    assert!(!helper.replace("\r\n", "").contains('\n'));
    assert!(dialog.proposal(&format!("{original}{helper}")).is_err());
    Ok(())
}

#[test]
#[cfg(feature = "wasm")]
fn script_insert_rust_ray_queries_coexists_with_assigned_entity_references() -> Result<()> {
    let mut dialog = Dialog::new(1, true);
    dialog.action = Action::RustRuntimeEntities;
    let source = "#![no_std]\r\npub mod entities {}\r\n";
    let (offset, helper) = dialog.proposal(source)?;
    assert_eq!(offset, source.len());
    let output = format!("{source}{helper}");
    assert!(syn::parse_file(&output).is_ok());
    assert!(helper.contains("wasm_import_module = \"zeph_runtime_entities_v1\""));
    assert!(helper.contains("pub struct RuntimeEntity(NonZeroU64)"));
    assert!(!helper.replace("\r\n", "").contains('\n'));
    assert!(dialog.proposal(&output).is_err());
    assert!(
        dialog
            .proposal("pub mod /* custom */ r#runtime_entities;")
            .is_err()
    );
    Ok(())
}

#[test]
#[cfg(feature = "wasm")]
fn script_insert_rust_trigger_events_reuses_the_existing_runtime_entity_type() -> Result<()> {
    let mut dialog = Dialog::new(1, true);
    dialog.action = Action::RustTriggerEvents;
    let module = include_str!("rust_runtime_entities.rs").replace("\r\n", "\n");
    for source in [
        "#![no_std]\r\n".to_owned(),
        format!("#![no_std]\n{module}\nfn after() {{}}\n").replace('\n', "\r\n"),
    ] {
        let (offset, helper) = dialog.proposal(&source)?;
        assert!(!helper.replace("\r\n", "").contains('\n'));
        let mut output = source;
        output.insert_str(offset, &helper);
        assert!(syn::parse_file(&output).is_ok());
        assert_eq!(output.matches("pub struct RuntimeEntity(").count(), 1);
        assert!(output.contains("pub mod trigger_events"));
        assert!(output.contains("zeph_trigger_events_v1"));
        assert!(dialog.proposal(&output).is_err());
    }
    let comment = format!("pub mod runtime_entities {{}}\n/*\n{module}\n*/");
    let nested = format!("mod nested {{\n{module}\n}}");
    assert!(dialog.proposal(&comment).is_err());
    assert!(dialog.proposal(&nested).is_err());
    Ok(())
}

#[test]
#[cfg(feature = "wasm")]
fn script_runtime_helpers_share_one_generated_runtime_entity() -> Result<()> {
    use Action::{
        RustPrefabSpawn, RustRuntimeProperties, RustTriggerEvents, RustVisualPointerEvents,
        RustWorldSelection,
    };

    let mut dialog = Dialog::new(1, true);
    for (first, second, third) in [
        (RustTriggerEvents, RustPrefabSpawn, RustRuntimeProperties),
        (RustTriggerEvents, RustRuntimeProperties, RustPrefabSpawn),
        (RustPrefabSpawn, RustTriggerEvents, RustRuntimeProperties),
        (RustPrefabSpawn, RustRuntimeProperties, RustTriggerEvents),
        (RustRuntimeProperties, RustTriggerEvents, RustPrefabSpawn),
        (RustRuntimeProperties, RustPrefabSpawn, RustTriggerEvents),
    ] {
        for pointer_position in 0..=3 {
            let mut source = "#![no_std]\r\n".to_owned();
            let mut actions = vec![first, second, third];
            actions.insert(pointer_position, RustVisualPointerEvents);
            actions.insert(3 - pointer_position, RustWorldSelection);
            for action in actions {
                dialog.action = action;
                let (offset, helper) = dialog.proposal(&source)?;
                assert!(!helper.replace("\r\n", "").contains('\n'));
                source.insert_str(offset, &helper);
            }
            assert!(syn::parse_file(&source).is_ok());
            assert_eq!(source.matches("pub struct RuntimeEntity(").count(), 1);
            assert!(source.contains("pub mod trigger_events"));
            assert!(source.contains("pub mod visual_pointer_events"));
            assert!(source.contains("zeph_visual_pointer_events_v1"));
            assert!(source.contains("pub mod world_selection"));
            assert!(source.contains("zeph_world_selection_v1"));
            assert!(source.contains("pub mod prefab_spawn"));
            assert!(source.contains("pub struct ComponentField"));
            assert!(
                source.contains("pub fn component(self, id: &str) -> Option<RuntimeComponent<'_>>")
            );
            assert!(source.contains("self.entity.field(self.id, field)"));
            assert!(dialog.proposal(&source).is_err());
        }
    }
    Ok(())
}

#[test]
#[cfg(feature = "wasm")]
fn script_insert_upgrades_legacy_runtime_component_helpers_in_place() -> Result<()> {
    use Action::{RustPrefabSpawn, RustRuntimeProperties, RustTriggerEvents};

    let runtime = include_str!("rust_runtime_entities.rs").replace("\r\n", "\n");
    let prefix = runtime.strip_suffix("}\n").unwrap();
    let properties = RUNTIME_PROPERTIES.replace("\r\n", "\n");
    let legacy = properties.split_once(RUNTIME_COMPONENT_IMPORT).unwrap().0;
    let trigger = TRIGGER_EVENTS.replace("\r\n", "\n");
    let spawn = PREFAB_SPAWN.replace("\r\n", "\n");
    let mut dialog = Dialog::new(1, true);
    for parts in [
        vec![legacy],
        vec![&trigger, legacy],
        vec![legacy, &spawn],
        vec![&trigger, legacy, &spawn],
        vec![&spawn, &trigger, legacy],
        vec![legacy, &spawn, &trigger],
    ] {
        for ending in ["\n", "\r\n"] {
            let original = format!(
                "#![no_std]\n{prefix}\n{}}}\nfn after() {{}}\n",
                parts.join("\n")
            );
            let mut source = original.replace('\n', ending);
            dialog.action = RustRuntimeProperties;
            let (offset, extra) = dialog.proposal(&source)?;
            assert!(extra.contains("fn has_component("));
            assert!(!extra.contains("fn resolve_component_field("));
            source.insert_str(offset, &extra);
            assert_eq!(
                source,
                original
                    .replacen(legacy, &properties, 1)
                    .replace('\n', ending)
            );
            assert!(syn::parse_file(&source).is_ok());
            assert!(dialog.proposal(&source).is_err());
            for (action, extension) in [(RustTriggerEvents, &trigger), (RustPrefabSpawn, &spawn)] {
                if !parts.contains(&extension.as_str()) {
                    dialog.action = action;
                    let (offset, helper) = dialog.proposal(&source)?;
                    source.insert_str(offset, &helper);
                }
            }
            assert!(syn::parse_file(&source).is_ok());
        }
    }
    for action in [RustTriggerEvents, RustPrefabSpawn] {
        dialog.action = action;
        assert!(dialog.proposal(&format!("{prefix}\n{legacy}}}\n")).is_ok());
    }
    Ok(())
}

#[test]
#[cfg(feature = "wasm")]
fn script_insert_upgrades_runtime_transform_setters_in_place() -> Result<()> {
    let runtime = include_str!("rust_runtime_entities.rs").replace("\r\n", "\n");
    let prefix = runtime.strip_suffix("}\n").unwrap();
    let properties = RUNTIME_PROPERTIES.replace("\r\n", "\n");
    let (previous, _) = properties.split_once(RUNTIME_TRANSFORM_SETTERS).unwrap();
    let trigger = TRIGGER_EVENTS.replace("\r\n", "\n");
    let original = format!("#![no_std]\n{prefix}\n{previous}\n{trigger}}}\nfn after() {{}}\n");
    let mut dialog = Dialog::new(1, true);
    for ending in ["\n", "\r\n"] {
        let mut source = original.replace('\n', ending);
        dialog.action = Action::RustPrefabSpawn;
        assert!(dialog.proposal(&source).is_ok());
        dialog.action = Action::RustRuntimeProperties;
        let (offset, setters) = dialog.proposal(&source)?;
        assert!(setters.contains("pub fn set_translation("));
        assert!(setters.contains("pub fn set_rotation_degrees("));
        assert!(setters.contains("pub fn set_scale("));
        assert!(!setters.contains("fn has_component("));
        source.insert_str(offset, &setters);
        assert_eq!(
            source,
            original
                .replacen(previous, &properties, 1)
                .replace('\n', ending)
        );
        assert!(syn::parse_file(&source).is_ok());
        assert!(dialog.proposal(&source).is_err());
    }
    Ok(())
}

#[test]
#[cfg(feature = "wasm")]
fn script_insert_upgrades_legacy_entity_references_in_place() -> Result<()> {
    let mut dialog = Dialog::new(1, true);
    dialog.action = Action::RustEntityReferences;
    let complete = include_str!("rust_entity_references.rs");
    let old_tail = concat!(
        "            unsafe { write(self.0.get(), field as u32, tag, x, y, z) != 0 }\n",
        "        }\n    }\n"
    );
    let body_end = complete.find(old_tail).unwrap() + old_tail.len();
    let legacy = format!("{}}}\n", &complete[..body_end]);
    let text_import = complete[..complete.find("fn read_native_text(").unwrap()]
        .rfind("    #[link(")
        .unwrap();
    let previous = format!("{}}}\n", &complete[..text_import - 1]);
    let before = "#![no_std]\nfn earlier() {}\n";
    let after = "fn update() { let _ = entities::get(\"door\"); }\n";
    for (old, adds_fields) in [(&legacy, true), (&previous, false)] {
        for ending in ["\n", "\r\n"] {
            let mut source = format!("{before}{old}{after}").replace('\n', ending);
            let (offset, field_methods) = dialog.proposal(&source)?;
            assert_eq!(&source[offset..offset + 1], "}");
            assert_eq!(field_methods.contains("fn resolve_native("), adds_fields);
            assert!(field_methods.contains("fn read_native_text("));
            assert!(!field_methods.contains("pub mod entities"));
            let expected = format!("{before}{complete}{after}").replace('\n', ending);
            source.insert_str(offset, &field_methods);
            assert_eq!(source, expected);
            assert!(syn::parse_file(&source).is_ok());
            assert!(dialog.proposal(&source).is_err());
        }
    }

    for foreign in [
        "pub mod /* custom */ r#entities;".to_owned(),
        format!("mod nested {{\n{previous}}}\n"),
        format!("mod entities {{}}\n/*\n{previous}*/\n"),
        previous.replace("fn outline_enabled", "fn visible"),
    ] {
        assert!(dialog.proposal(&foreign).is_err());
    }
    Ok(())
}
