use std::fmt::Write as _;

use mlua::{Lua, LuaOptions, StdLib, Table, Value};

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
         export type ZephGameplayContext = {triggers: {ZephTriggerEvent}, values: {[string]: ZephGameplayValue}, integers: {[string]: number}, ui: {[string]: ZephWidgetState?}, ui_events: {ZephUiActivation}}\n\
         export type ZephGameplayWrites = {values: {[string]: ZephGameplayValue}?, integers: {[string]: number}?, visible: boolean?, ui: {[string]: ZephWidgetPatch}?}\n\
         export type ZephGameplayUpdate<T> = (tick: number, actors: {ZephActor}, speed: number, properties: T, gameplay: ZephGameplayContext) -> ({ZephMove}, ZephGameplayWrites?)\n",
    );
    source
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
