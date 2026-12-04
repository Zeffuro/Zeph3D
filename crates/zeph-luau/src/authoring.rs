use std::fmt::Write as _;

use mlua::{Lua, LuaOptions, StdLib, Table, Value};
use zeph_gameplay::properties::{
    ANIMATION_COMPONENT_ID, ANIMATION_STATE_FIELD,
    references::{NativeField, NativeKind},
};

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
    entity_definitions_for_solver(fields, false)
}

pub fn entity_definitions_with_read_only_fields(
    fields: impl IntoIterator<Item = (NativeField, Option<&'static str>)>,
) -> String {
    entity_definitions_for_solver(fields, true)
}

fn entity_definitions_for_solver(
    fields: impl IntoIterator<Item = (NativeField, Option<&'static str>)>,
    read_only_modifiers: bool,
) -> String {
    let fields = fields.into_iter().collect::<Vec<_>>();
    let mut source = String::from("export type ZephActor = { [number]: number");
    for &(name, _) in ACTOR_FIELDS {
        write!(&mut source, ", {name}: number").unwrap();
    }
    source.push_str(
        " }\nexport type ZephMove = {number}\n\
         export type ZephEntityUpdate = (tick: number, actors: {ZephActor}, speed: number) -> {ZephMove}\n\
         export type ZephConfiguredUpdate<T> = (tick: number, actors: {ZephActor}, speed: number, properties: T) -> {ZephMove}\n\
         export type ZephTriggerEvent = {trigger: string, phase: \"entered\" | \"exited\" | \"interacted\", trigger_entity: ZephRuntimeEntity?, actor: ZephRuntimeEntity?}\n\
         export type ZephVisualPointerEvent = {phase: \"entered\" | \"exited\", entity: ZephRuntimeEntity?}\n\
         export type ZephWorldSelection = {focused: ZephRuntimeEntity?, activated: ZephRuntimeEntity?}\n\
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
         export type ZephGameplayContext = {triggers: {ZephTriggerEvent}, values: {[string]: ZephGameplayValue}, integers: {[string]: number}, ui: {[string]: ZephWidgetState?}, ui_events: {ZephUiActivation}, visual_pointer_events: {ZephVisualPointerEvent}, world_selection: ZephWorldSelection?, actions: {{[string]: ZephActionState?}}, catalog: ZephCatalog?, camera: ZephCameraState?, outline: ZephOutline?}\n\
         export type ZephGameplayWrites = {values: {[string]: ZephGameplayValue}?, integers: {[string]: number}?, visible: boolean?, ui: {[string]: ZephWidgetPatch}?, camera: ZephCameraCommand?, outline: ZephOutlinePatch?}\n\
         export type ZephGameplayUpdate<T> = (tick: number, actors: {ZephActor}, speed: number, properties: T, gameplay: ZephGameplayContext) -> ({ZephMove}, ZephGameplayWrites?)\n",
    );
    // The global definitions file cannot see an individual script's declarations.
    let read = if read_only_modifiers { "read " } else { "" };
    write!(
        source,
        "export type ZephPropertyVector = {{x: number, y: number, z: number}}\n\
         export type ZephPropertyValue = boolean | number | string | ZephPropertyVector\n\
         export type ZephRuntimeTransform = {{\n\
             --- Local position. Physics and movement drivers can reserve the Transform.\n\
             translation: ZephPropertyVector?,\n\
             --- Local XYZ rotation in degrees.\n\
             rotation_degrees: ZephPropertyVector?,\n\
             --- Local scale. Each axis keeps its original sign during Play.\n\
             scale: ZephPropertyVector?,\n\
         }}\n\
         export type ZephRuntimeOutline = {{enabled: boolean?, width: number?, red: number?, green: number?, blue: number?, pixelated: boolean?, on_hover: boolean?}}\n\
         export type ZephRuntimeEntity = {{\n\
             --- Read the entity's current local translation. Returns nil if it is gone.\n\
             {read}translation: (self: ZephRuntimeEntity) -> ZephPropertyVector?,\n\
             --- Stage a local position change. Returns false if the Transform cannot be moved.\n\
             {read}set_translation: (self: ZephRuntimeEntity, value: ZephPropertyVector) -> boolean,\n\
             --- Stage a local XYZ rotation in degrees. Returns false if rejected.\n\
             {read}set_rotation_degrees: (self: ZephRuntimeEntity, value: ZephPropertyVector) -> boolean,\n\
             --- Stage a local scale change. Each axis keeps its original sign during Play.\n\
             {read}set_scale: (self: ZephRuntimeEntity, value: ZephPropertyVector) -> boolean,\n\
             --- Stage a change to an Outline component already on the entity.\n\
             {read}set_outline_enabled: (self: ZephRuntimeEntity, enabled: boolean) -> boolean,\n\
             {read}transform: ZephRuntimeTransform?,\n\
             {read}outline: ZephRuntimeOutline?,\n\
             --- Resolve a registered component present on this live entity. Returns nil if unavailable.\n\
             {read}component: ",
    )
    .unwrap();
    write_component_overloads(
        &mut source,
        "ZephRuntimeEntity",
        fields.iter().copied(),
        read_only_modifiers,
    );
    writeln!(
        source,
        ",\n\
             --- Read a live direct child by one-based index.\n\
             {read}child: (self: ZephRuntimeEntity, index: number) -> ZephRuntimeEntity?,\n\
         }}\n\
         export type ZephRayHit3D = {{position: ZephPropertyVector, normal: ZephPropertyVector, distance: number, entity: ZephRuntimeEntity?}}\n\
         export type ZephRayOptions3D = {{mask: number?, include_sensors: boolean?, exclude_self: boolean?}}\n\
         declare physics: {{\n\
             --- Cast against 3D scene collision from a fixed update. Returns the nearest hit, or nil.\n\
             raycast3d: (origin: ZephPropertyVector, direction: ZephPropertyVector, distance: number, options: ZephRayOptions3D?) -> (ZephRayHit3D?, string?),\n\
         }}",
    )
    .unwrap();
    write!(
        source,
        "declare world: {{\n\
             --- Stage a configured prefab for this entity's fixed update.\n\
             {read}spawn: (prefab: string?, position: ZephPropertyVector) -> (ZephRuntimeEntity?, string?),\n\
             --- Stage removal of an instance spawned by this entity.\n\
             {read}despawn: (entity: ZephRuntimeEntity) -> boolean,\n\
         }}\n",
    )
    .unwrap();
    source.push_str(
        "export type ZephScriptProperties = {[string]: any}\n\
         declare script: ZephScriptProperties\n\
         export type ZephEntityTransform = {translation: ZephPropertyVector, rotation_degrees: ZephPropertyVector, scale: ZephPropertyVector}\n\
         export type ZephReferencedOutline = {enabled: boolean, width: number, red: number, green: number, blue: number, pixelated: boolean, on_hover: boolean}\n\
         --- Live fields follow the registered schema. Check a field's type before using it in arithmetic. The runtime validates writes.\n\
         export type ZephNativeComponent = {[string]: ZephPropertyValue?}\n\
         export type ZephReferencedEntity = {\n\
             transform: ZephEntityTransform, outline: ZephReferencedOutline?,\n\
             --- Resolve a native component present on this entity during its fixed update.\n\
             component: ",
    );
    write_component_overloads(
        &mut source,
        "ZephReferencedEntity",
        fields,
        read_only_modifiers,
    );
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
    entity: &str,
    fields: impl IntoIterator<Item = (NativeField, Option<&'static str>)>,
    read_only_modifiers: bool,
) {
    let mut groups = std::collections::BTreeMap::new();
    for (field, description) in fields {
        groups
            .entry(field.component)
            .or_insert_with(Vec::new)
            .push((field, description));
    }
    let read = if read_only_modifiers { "read " } else { "" };
    // The writable indexer would let the read-only solver bypass the explicit state field.
    let inputs = if read_only_modifiers {
        ""
    } else {
        "[string]: (boolean | number)?\n"
    };
    write!(
        source,
        "((self: {entity}, id: {ANIMATION_COMPONENT_ID:?}) -> {{\n\
             --- Name of the active animation state at the start of this tick. Read only.\n\
             {read}[{ANIMATION_STATE_FIELD:?}]: string,\n\
             {inputs}\
         }}?) & "
    )
    .unwrap();
    for (component, fields) in groups {
        writeln!(source, "((self: {entity}, id: {component:?}) -> {{").unwrap();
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
            let modifier = if read_only_modifiers && !field.writable {
                "read "
            } else {
                ""
            };
            writeln!(source, "{modifier}[{:?}]: {kind},", field.id).unwrap();
        }
        source.push_str("}?) & ");
    }
    write!(
        source,
        "((self: {entity}, id: string) -> ZephNativeComponent?)"
    )
    .unwrap();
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
    assert!(definitions.contains("ZephNativeComponent = {[string]: ZephPropertyValue?}"));
    assert!(definitions.contains("id: \"zeph/animation-state-machine\""));
    assert!(definitions.contains("[\"state\"]: string"));
    assert!(
        definitions
            .contains("& ((self: ZephReferencedEntity, id: string) -> ZephNativeComponent?)")
    );
    assert!(definitions.contains("field: \"translation\" | \"rotation_degrees\" | \"scale\") -> ZephTypedPropertyHandle<ZephPropertyVector, ZephPropertyVector>"));
    assert!(definitions.contains("field: \"enabled\" | \"pixelated\" | \"on_hover\") -> ZephTypedPropertyHandle<boolean?, boolean>"));
    assert!(
        definitions.contains(
            "component: \"zeph/script-properties\", field: string) -> ZephPropertyHandle"
        )
    );
}

#[cfg(test)]
#[test]
fn visual_pointer_event_definitions_expose_optional_handles_in_both_solvers() {
    for definitions in [
        entity_definitions(),
        entity_definitions_with_read_only_fields([]),
    ] {
        assert!(definitions.contains("visual_pointer_events: {ZephVisualPointerEvent}"));
        assert!(definitions.contains(
            "type ZephVisualPointerEvent = {phase: \"entered\" | \"exited\", entity: ZephRuntimeEntity?}"
        ));
    }
}

#[test]
fn trigger_definitions_expose_optional_participants_in_both_solvers() {
    for definitions in [
        entity_definitions(),
        entity_definitions_with_read_only_fields([]),
    ] {
        assert!(
            definitions.contains("trigger_entity: ZephRuntimeEntity?, actor: ZephRuntimeEntity?")
        );
        assert!(definitions.contains("transform: ZephRuntimeTransform?"));
        assert!(definitions.contains("outline: ZephRuntimeOutline?"));
        assert!(definitions.contains(
            "component: ((self: ZephRuntimeEntity, id: \"zeph/animation-state-machine\")"
        ));
        assert!(
            definitions
                .contains("& ((self: ZephRuntimeEntity, id: string) -> ZephNativeComponent?)")
        );
        assert!(
            definitions
                .contains("child: (self: ZephRuntimeEntity, index: number) -> ZephRuntimeEntity?")
        );
    }
    let strict = entity_definitions_with_read_only_fields([]);
    assert!(strict.contains("translation: ZephPropertyVector?,"));
    assert!(!strict.contains("read rotation_degrees: ZephPropertyVector?,"));
    assert!(strict.contains("read transform: ZephRuntimeTransform?"));
    assert!(strict.contains(
        "read set_translation: (self: ZephRuntimeEntity, value: ZephPropertyVector) -> boolean"
    ));
}

#[cfg(test)]
#[test]
fn world_definitions_expose_script_prefab_spawn_in_both_solvers() {
    let spawn =
        "spawn: (prefab: string?, position: ZephPropertyVector) -> (ZephRuntimeEntity?, string?)";
    let despawn = "despawn: (entity: ZephRuntimeEntity) -> boolean";
    let classic = entity_definitions();
    assert!(classic.contains("declare world: {"));
    assert!(classic.contains(spawn) && classic.contains(despawn));
    assert!(!classic.contains("read spawn:"));
    let current = entity_definitions_with_read_only_fields([]);
    assert!(current.contains(&format!("read {spawn}")));
    assert!(current.contains(&format!("read {despawn}")));
}

#[cfg(test)]
#[test]
fn native_component_definitions_document_read_only_fields() {
    let distance = NativeField {
        component: "example/patrol",
        id: "distance",
        kind: NativeKind::Number {
            min: 0.0,
            max: 10.0,
        },
        writable: false,
    };
    let speed = NativeField {
        id: "speed",
        writable: true,
        ..distance
    };
    let definitions = entity_definitions_with_fields([
        (distance, Some("Traveled distance.")),
        (speed, Some("Travel speed.")),
    ]);
    assert!(
        definitions.contains("--- Read only.\n--- Traveled distance.\n[\"distance\"]: number,")
    );
    assert!(definitions.contains("--- Travel speed.\n[\"speed\"]: number,"));
    let definitions = entity_definitions_with_read_only_fields([(distance, None), (speed, None)]);
    for entity in ["ZephRuntimeEntity", "ZephReferencedEntity"] {
        let (_, typed) = definitions
            .split_once(&format!("((self: {entity}, id: \"example/patrol\") -> {{"))
            .unwrap();
        let (fields, fallback) = typed.split_once("}?) & ").unwrap();
        assert!(fields.contains("read [\"distance\"]: number,"));
        assert!(fields.contains("\n[\"speed\"]: number,"));
        assert!(fallback.starts_with(&format!(
            "((self: {entity}, id: string) -> ZephNativeComponent?)"
        )));
    }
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
