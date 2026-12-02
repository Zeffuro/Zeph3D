use std::fmt::Write as _;

use mlua::{Lua, LuaOptions, StdLib, Table, Value};
use zeph_gameplay::properties::references::{NativeField, NativeKind};

use super::{ACTOR_FIELDS, GLOBALS, MATH};

/// Check the syntax of an editor buffer without executing it.
pub fn check_syntax(source: &str) -> mlua::Result<()> {
    mlua::chunk::Compiler::new()
        .compile(source)
        .map(|_| ())
        .map_err(|error| {
            let mlua::Error::SyntaxError {
                message,
                incomplete_input,
            } = error
            else {
                return error;
            };
            let message = match message.split_once(": ") {
                Some((line, detail)) if line.parse::<usize>().is_ok() => {
                    format!("Line {line} · {detail}")
                }
                _ => message,
            };
            mlua::Error::SyntaxError {
                message,
                incomplete_input,
            }
        })
}

/// Types for an attached entity script, which can read its own local position.
pub fn entity_definitions() -> String {
    entity_definitions_with_fields([])
}

pub fn entity_definitions_with_fields(
    fields: impl IntoIterator<Item = (NativeField, Option<&'static str>)>,
) -> String {
    let mut source = String::from("export type ZephActor = { [number]: number");
    for &(name, _) in ACTOR_FIELDS {
        write!(&mut source, ", {name}: number").unwrap();
    }
    source.push_str(
        " }\nexport type ZephMove = {number}\n\
         export type ZephEntityUpdate = (tick: number, actors: {ZephActor}, speed: number) -> {ZephMove}\n\
         export type ZephConfiguredUpdate<T> = (tick: number, actors: {ZephActor}, speed: number, properties: T) -> {ZephMove}\n\
         export type ZephTriggerEvent = {trigger: string, phase: \"entered\" | \"exited\" | \"interacted\"}\n\
         export type ZephGameplayItem = {id: string, label: string}\n\
         export type ZephGameplayValue = number | boolean | string | {ZephGameplayItem}\n\
         export type ZephWidgetState = {visible: boolean, enabled: boolean}\n\
         export type ZephWidgetPatch = {visible: boolean?, enabled: boolean?}\n\
         export type ZephUiActivation = {name: string, kind: \"activated\"}\n\
         export type ZephActionState = {held: boolean, pressed: boolean, released: boolean}\n\
         export type ZephCatalogItem = {id: string, name: string, description: string}\n\
         export type ZephCatalogQuestStage = {id: string, objective: string, signal: string, required_item: string?}\n\
         export type ZephCatalogQuest = {id: string, title: string, objective: string, required_item: string?, dialogue: string?, stages: {ZephCatalogQuestStage}}\n\
         export type ZephCatalogDialogueChoice = {id: string, label: string, next: string}\n\
         export type ZephCatalogDialogue = {id: string, speaker: string, text: string, next: string?, choices: {ZephCatalogDialogueChoice}}\n\
         export type ZephCatalog = {item: (id: string) -> ZephCatalogItem?, quest: (id: string) -> ZephCatalogQuest?, dialogue: (id: string) -> ZephCatalogDialogue?}\n\
         export type ZephCameraState = {active: boolean, scripted: boolean, can_request: boolean}\n\
         export type ZephCameraCommand = {action: \"play\", view: string, hold_ticks: number?, return_ticks: number?, face: string?} | {action: \"return\"}\n\
         export type ZephOutlineColor = {r: number, g: number, b: number}\n\
         export type ZephOutline = {enabled: boolean, width: number, color: ZephOutlineColor, pixelated: boolean, on_hover: boolean}\n\
         export type ZephOutlinePatch = {enabled: boolean?, width: number?, color: ZephOutlineColor?, pixelated: boolean?, on_hover: boolean?}\n\
         export type ZephGameplayContext = {triggers: {ZephTriggerEvent}, values: {[string]: ZephGameplayValue}, integers: {[string]: number}, ui: {[string]: ZephWidgetState?}, ui_events: {ZephUiActivation}, actions: {{[string]: ZephActionState?}}, catalog: ZephCatalog?, camera: ZephCameraState?, outline: ZephOutline?}\n\
         export type ZephGameplayWrites = {values: {[string]: ZephGameplayValue}?, integers: {[string]: number}?, visible: boolean?, ui: {[string]: ZephWidgetPatch}?, camera: ZephCameraCommand?, outline: ZephOutlinePatch?}\n\
         export type ZephGameplayUpdate<T> = (tick: number, actors: {ZephActor}, speed: number, properties: T, gameplay: ZephGameplayContext) -> ({ZephMove}, ZephGameplayWrites?)\n",
    );
    // The global definitions file cannot see an individual script's declarations.
    source.push_str(
        "export type ZephPropertyVector = {x: number, y: number, z: number}\n\
         export type ZephPropertyValue = boolean | number | string | ZephPropertyVector\n\
         export type ZephScriptProperties = {[string]: any}\n\
         declare script: ZephScriptProperties\n\
         export type ZephEntityTransform = {translation: ZephPropertyVector, rotation_degrees: ZephPropertyVector, scale: ZephPropertyVector}\n\
         export type ZephReferencedOutline = {enabled: boolean, width: number, red: number, green: number, blue: number, pixelated: boolean, on_hover: boolean}\n\
         --- Live fields follow the registered schema. Check a field's type before using it in arithmetic. The runtime validates writes.\n\
         export type ZephNativeComponent = {[string]: (boolean | number | ZephPropertyVector)?}\n\
         export type ZephReferencedEntity = {\n\
             transform: ZephEntityTransform, outline: ZephReferencedOutline?,\n\
             --- Resolve a native component present on this entity during its fixed update.\n\
             component: ",
    );
    write_component_overloads(&mut source, fields);
    source.push_str(
        ",\n}\n\
         export type ZephEntityReferences = {[string]: ZephReferencedEntity?}\n\
         declare entities: ZephEntityReferences\n\
         export type ZephTypedPropertyHandle<Read, Write> = {get: (self: ZephTypedPropertyHandle<Read, Write>) -> Read, set: (self: ZephTypedPropertyHandle<Read, Write>, value: Write) -> ()}\n\
         export type ZephPropertyHandle = ZephTypedPropertyHandle<ZephPropertyValue?, ZephPropertyValue>\n\
         declare property: ((component: \"zeph/transform\", field: \"translation\" | \"rotation_degrees\" | \"scale\") -> ZephTypedPropertyHandle<ZephPropertyVector, ZephPropertyVector>)\n\
             & ((component: \"zeph/outline\", field: \"enabled\" | \"pixelated\" | \"on_hover\") -> ZephTypedPropertyHandle<boolean?, boolean>)\n\
             & ((component: \"zeph/outline\", field: \"width\" | \"red\" | \"green\" | \"blue\") -> ZephTypedPropertyHandle<number?, number>)\n\
             & ((component: \"zeph/script-properties\", field: string) -> ZephPropertyHandle)\n\
             & ((component: string, field: string) -> ZephPropertyHandle)\n",
    );
    source
}

fn write_component_overloads(
    source: &mut String,
    fields: impl IntoIterator<Item = (NativeField, Option<&'static str>)>,
) {
    let mut groups = std::collections::BTreeMap::new();
    for (field, description) in fields {
        groups
            .entry(field.component)
            .or_insert_with(Vec::new)
            .push((field, description));
    }
    let generic = "(self: ZephReferencedEntity, id: string) -> ZephNativeComponent?";
    if groups.is_empty() {
        source.push_str(generic);
        return;
    }
    for (component, fields) in groups {
        writeln!(
            source,
            "((self: ZephReferencedEntity, id: {component:?}) -> {{"
        )
        .unwrap();
        for (field, description) in fields {
            let kind = match field.kind {
                NativeKind::Bool => "boolean",
                NativeKind::Number { .. } => "number",
                NativeKind::Vector3 => "ZephPropertyVector",
            };
            if !field.writable {
                source.push_str("--- Read only.\n");
            }
            if let Some(description) = description {
                for line in description.lines() {
                    writeln!(source, "--- {line}").unwrap();
                }
            }
            writeln!(source, "[{:?}]: {kind},", field.id).unwrap();
        }
        source.push_str("}?) & ");
    }
    write!(source, "({generic})").unwrap();
}

#[cfg(test)]
#[test]
fn property_definitions_distinguish_fixed_handles_and_include_declared_strings() {
    let definitions = entity_definitions();
    assert!(definitions.contains("boolean | number | string | ZephPropertyVector"));
    assert!(definitions.contains("declare script: ZephScriptProperties"));
    assert!(definitions.contains("declare entities: ZephEntityReferences"));
    assert!(
        definitions.contains("transform: ZephEntityTransform, outline: ZephReferencedOutline?")
    );
    assert!(
        definitions
            .contains("ZephNativeComponent = {[string]: (boolean | number | ZephPropertyVector)?}")
    );
    assert!(
        definitions.contains(
            "component: (self: ZephReferencedEntity, id: string) -> ZephNativeComponent?"
        )
    );
    assert!(definitions.contains("field: \"translation\" | \"rotation_degrees\" | \"scale\") -> ZephTypedPropertyHandle<ZephPropertyVector, ZephPropertyVector>"));
    assert!(definitions.contains("field: \"enabled\" | \"pixelated\" | \"on_hover\") -> ZephTypedPropertyHandle<boolean?, boolean>"));
    assert!(
        definitions.contains(
            "component: \"zeph/script-properties\", field: string) -> ZephPropertyHandle"
        )
    );
}

/// Standard language-server bindings excluded by the Zeph3D runtime environment.
pub fn disabled_standard_globals() -> mlua::Result<Vec<String>> {
    // The stand-alone analyzer also offers CLI bindings such as require.
    const GLOBAL_BINDINGS: &[&str] = &[
        "_G",
        "_VERSION",
        "bit32",
        "buffer",
        "collectgarbage",
        "coroutine",
        "debug",
        "gcinfo",
        "getfenv",
        "getmetatable",
        "integer",
        "loadstring",
        "newproxy",
        "os",
        "pcall",
        "print",
        "rawequal",
        "rawget",
        "rawlen",
        "rawset",
        "require",
        "setfenv",
        "setmetatable",
        "string",
        "table",
        "unpack",
        "utf8",
        "vector",
        "xpcall",
    ];
    let mut disabled: Vec<_> = GLOBAL_BINDINGS
        .iter()
        .copied()
        .filter(|name| !GLOBALS.contains(name))
        .map(str::to_owned)
        .collect();
    let lua = Lua::new_with(StdLib::MATH, LuaOptions::default())?;
    let math: Table = lua.globals().get("math")?;
    for property in math.pairs::<String, Value>() {
        let (name, _) = property?;
        if !MATH.contains(&name.as_str()) {
            disabled.push(format!("math.{name}"));
        }
    }
    disabled.sort_unstable();
    Ok(disabled)
}
