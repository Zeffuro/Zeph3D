use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::script_properties::{ScriptProperties, ScriptPropertyKind as PropertyKind};

use super::{ScriptEditor, language::Language};

mod picker;
mod property;
mod property_reader;
use property::Property;

#[cfg(all(test, feature = "wasm"))]
pub(in crate::editor) fn rust_property_reader(source: &str, name: &str) -> Result<String> {
    property_reader::proposal(source, name)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Property,
    EntityUpdate,
    SceneUpdate,
    LuauAnimationReference,
    RustUpdate,
    RustPosition,
    RustMove,
    RustReadProperty,
    RustInputActions,
    RustOutline,
    RustEntityProperties,
    RustEntityReferences,
    RustRuntimeEntities,
    RustRuntimeProperties,
    RustTriggerEvents,
    RustVisualPointerEvents,
    RustWorldSelection,
    RustPrefabSpawn,
    RustGameplay,
    RustGameplayCatalog,
    RustUiWidgets,
}

pub(super) struct Dialog {
    revision: u64,
    rust: bool,
    action: Action,
    property: Property,
    property_to_read: String,
    error: Option<String>,
    search: String,
    focus_search: bool,
}

impl Dialog {
    pub(super) fn new(revision: u64, rust: bool) -> Self {
        Self {
            revision,
            rust,
            action: Action::Property,
            property: Property::default(),
            property_to_read: String::new(),
            error: None,
            search: String::new(),
            focus_search: true,
        }
    }

    fn proposal(&self, source: &str) -> Result<(usize, String)> {
        let newline = if source
            .split_once('\n')
            .is_some_and(|(first, _)| first.ends_with('\r'))
        {
            "\r\n"
        } else {
            "\n"
        };
        let (offset, insertion) = match self.action {
            Action::Property => {
                let line = self.property.declaration(self.rust)?;
                let offset = if self.rust {
                    Language::rust_property_header_start(source)
                } else {
                    source
                        .split_inclusive('\n')
                        .take_while(|line| {
                            line.trim().is_empty() || line.trim_start().starts_with("--!")
                        })
                        .map(str::len)
                        .sum()
                };
                let prefix = source[..offset].trim_start_matches('\u{feff}');
                let gap = if !prefix.is_empty() && !prefix.ends_with('\n') {
                    newline
                } else {
                    ""
                };
                let insertion = format!("{gap}{line}{newline}");
                let mut candidate = source.to_owned();
                candidate.insert_str(offset, &insertion);
                let properties = if self.rust {
                    ScriptProperties::parse_rust(&candidate)?
                } else {
                    ScriptProperties::parse(&candidate)?
                };
                ensure!(
                    properties
                        .fields()
                        .iter()
                        .any(|field| field.name == self.property.name.trim()),
                    "The declaration must be in the script's initial comment header."
                );
                (offset, insertion)
            }
            Action::EntityUpdate | Action::SceneUpdate => {
                let hook = self.luau_snippet(source)?;
                let gap = if !source.is_empty() && !source.ends_with('\n') {
                    newline
                } else {
                    ""
                };
                let insertion = format!("{gap}{}", hook.replace('\n', newline));
                #[cfg(feature = "luau")]
                zeph_luau::authoring::check_syntax(&format!("{source}{insertion}"))
                    .context("Insert fixed update")?;
                (source.len(), insertion)
            }
            Action::LuauAnimationReference => {
                let offset = Language::luau_content_start(source);
                let snippet = self.luau_snippet(source)?.replace('\n', newline);
                let prefix = source[..offset].trim_start_matches('\u{feff}');
                let gap = if !prefix.is_empty() && !prefix.ends_with('\n') {
                    newline
                } else {
                    ""
                };
                let insertion = format!("{gap}{snippet}{newline}");
                #[cfg(feature = "luau")]
                {
                    let mut candidate = source.to_owned();
                    candidate.insert_str(offset, &insertion);
                    zeph_luau::authoring::check_syntax(&candidate)
                        .context("Insert animation state reader")?;
                }
                (offset, insertion)
            }
            Action::RustUpdate
            | Action::RustPosition
            | Action::RustMove
            | Action::RustReadProperty
            | Action::RustInputActions
            | Action::RustOutline
            | Action::RustEntityProperties
            | Action::RustEntityReferences
            | Action::RustRuntimeEntities
            | Action::RustRuntimeProperties
            | Action::RustTriggerEvents
            | Action::RustVisualPointerEvents
            | Action::RustWorldSelection
            | Action::RustPrefabSpawn
            | Action::RustGameplay
            | Action::RustGameplayCatalog
            | Action::RustUiWidgets => {
                let (offset, snippet) = self.rust_proposal(source)?;
                let mut insertion = String::new();
                if offset == source.len() && !source.is_empty() {
                    if !source.ends_with('\n') {
                        insertion.push_str(newline);
                    }
                    insertion.push_str(newline);
                }
                insertion.push_str(&snippet.replace('\n', newline));
                (offset, insertion)
            }
        };
        ensure!(
            source.len() + insertion.len() <= zeph_asset::MAX_SCRIPT_SOURCE_BYTES,
            "The script would exceed the 64 KiB source limit"
        );
        Ok((offset, insertion))
    }

    fn luau_snippet(&self, source: &str) -> Result<String> {
        if self.action == Action::LuauAnimationReference {
            ensure!(
                !source.contains("function read_animation_state("),
                "read_animation_state already exists."
            );
            return Ok(format!(
                "local function read_animation_state(target: ZephReferencedEntity?): string?\n    if not target then return nil end\n    local animator = target:component(\"{}\")\n    return if animator then animator.state else nil\nend\n",
                zeph_render::ANIMATION_COMPONENT_ID,
            ));
        }
        ensure!(
            Language::can_insert_hook(source),
            "Insert the fixed-update hook before adding executable code."
        );
        let properties = ScriptProperties::parse(source)?;
        ensure!(
            self.action != Action::SceneUpdate || properties.fields().is_empty(),
            "Inspector properties belong to entity scripts."
        );
        Ok(if self.action == Action::EntityUpdate {
            entity_hook(&properties)
        } else {
            "type Actor = { id: number, x: number, y: number, z: number }\n\nreturn function(tick: number, actors: {Actor}): {{number}}\n    return {}\nend\n".into()
        })
    }

    fn rust_proposal(&self, source: &str) -> Result<(usize, String)> {
        match self.action {
            Action::RustEntityReferences => rust_entity_reference_snippet(source),
            Action::RustRuntimeProperties => rust_runtime_extension(
                source,
                RUNTIME_PROPERTIES,
                [
                    TRIGGER_EVENTS,
                    PREFAB_SPAWN,
                    VISUAL_POINTER_EVENTS,
                    WORLD_SELECTION,
                ],
                "Runtime entity properties",
            ),
            Action::RustTriggerEvents => rust_runtime_extension(
                source,
                TRIGGER_EVENTS,
                [
                    PREFAB_SPAWN,
                    RUNTIME_PROPERTIES,
                    VISUAL_POINTER_EVENTS,
                    WORLD_SELECTION,
                ],
                "Trigger events",
            ),
            Action::RustVisualPointerEvents => rust_runtime_extension(
                source,
                VISUAL_POINTER_EVENTS,
                [
                    TRIGGER_EVENTS,
                    PREFAB_SPAWN,
                    RUNTIME_PROPERTIES,
                    WORLD_SELECTION,
                ],
                "Visual pointer events",
            ),
            Action::RustWorldSelection => rust_runtime_extension(
                source,
                WORLD_SELECTION,
                [
                    TRIGGER_EVENTS,
                    PREFAB_SPAWN,
                    RUNTIME_PROPERTIES,
                    VISUAL_POINTER_EVENTS,
                ],
                "World selection",
            ),
            Action::RustPrefabSpawn => rust_runtime_extension(
                source,
                PREFAB_SPAWN,
                [
                    TRIGGER_EVENTS,
                    RUNTIME_PROPERTIES,
                    VISUAL_POINTER_EVENTS,
                    WORLD_SELECTION,
                ],
                "Prefab spawning",
            ),
            _ => self
                .rust_snippet(source)
                .map(|snippet| (source.len(), snippet)),
        }
    }

    fn rust_snippet(&self, source: &str) -> Result<String> {
        match self.action {
            Action::RustUpdate => {
                ensure!(
                    Language::can_insert_rust_hook(source),
                    "Insert the Rust module before adding executable code."
                );
                #[cfg(feature = "wasm")]
                return Ok(crate::editor::project_rust::SCRIPT_TEMPLATE.into());
                #[cfg(not(feature = "wasm"))]
                anyhow::bail!("Rust scripting requires Wasm support");
            }
            Action::RustPosition => {
                ensure!(
                    source.contains("fn position("),
                    "This script needs the position host import."
                );
                ensure!(
                    !source.contains("fn self_position("),
                    "self_position already exists."
                );
                Ok(
                    "fn self_position() -> [f32; 3] {\n    unsafe { [position(1, 0), position(1, 1), position(1, 2)] }\n}\n".into(),
                )
            }
            Action::RustMove => {
                ensure!(
                    source.contains("fn move_actor("),
                    "This script needs the move_actor host import."
                );
                ensure!(
                    !source.contains("fn set_self_position("),
                    "set_self_position already exists."
                );
                Ok(
                    "fn set_self_position(x: f32, y: f32, z: f32) {\n    unsafe { move_actor(1, x, y, z) };\n}\n".into(),
                )
            }
            Action::RustReadProperty => property_reader::proposal(source, &self.property_to_read),
            Action::RustInputActions => {
                ensure!(
                    !Language::has_rust_declaration(source, "input"),
                    "This script already has a declaration named input."
                );
                Ok(include_str!("insertion/rust_input_actions.rs").into())
            }
            Action::RustOutline => {
                ensure!(
                    !Language::has_rust_declaration(source, "outline"),
                    "This script already has a declaration named outline."
                );
                Ok(include_str!("insertion/rust_outline.rs").into())
            }
            Action::RustEntityProperties => {
                let entity = include_str!("insertion/rust_entity_properties.rs");
                let props = include_str!("insertion/rust_script_properties.rs");
                let has_props = Language::has_rust_declaration(source, "props");
                if !Language::has_rust_declaration(source, "entity_properties") {
                    return Ok(if has_props {
                        entity.into()
                    } else {
                        format!("{entity}\n{props}")
                    });
                }
                ensure!(
                    has_generated_entity_properties_module(source, entity),
                    "This script already has a declaration named entity_properties."
                );
                ensure!(
                    !has_props,
                    "This script already has a declaration named props."
                );
                Ok(props.into())
            }
            Action::RustRuntimeEntities => {
                ensure!(
                    !Language::has_rust_declaration(source, "runtime_entities"),
                    "This script already has a declaration named runtime_entities."
                );
                Ok(include_str!("insertion/rust_runtime_entities.rs").replace("\r\n", "\n"))
            }
            Action::RustGameplay => {
                ensure!(
                    !source.contains("zeph_gameplay_v1"),
                    "This script already has the gameplay variable imports."
                );
                Ok(include_str!("insertion/rust_gameplay.rs").into())
            }
            Action::RustGameplayCatalog => {
                ensure!(
                    !Language::has_rust_declaration(source, "catalog"),
                    "This script already has a declaration named catalog."
                );
                Ok(include_str!("insertion/rust_gameplay_catalog.rs").into())
            }
            Action::RustUiWidgets => {
                ensure!(
                    !source.contains("zeph_ui_v1"),
                    "This script already has the UI widget imports."
                );
                Ok(include_str!("insertion/rust_ui_widgets.rs").into())
            }
            _ => unreachable!("Rust insertion action"),
        }
    }
}

const TRIGGER_EVENTS: &str = include_str!("insertion/rust_trigger_events.rs");
const VISUAL_POINTER_EVENTS: &str = include_str!("insertion/rust_visual_pointer_events.rs");
const WORLD_SELECTION: &str = include_str!("insertion/rust_world_selection.rs");
const PREFAB_SPAWN: &str = include_str!("insertion/rust_prefab_spawn.rs");
const RUNTIME_PROPERTIES: &str = include_str!("insertion/rust_runtime_properties.rs");
const RUNTIME_COMPONENT_IMPORT: &str = concat!(
    "\n    #[link(wasm_import_module = \"zeph_runtime_entities_v1\")]\n",
    "    unsafe extern \"C\" {\n        fn has_component("
);
const RUNTIME_TRANSFORM_SETTERS: &str =
    "\n    impl RuntimeEntity {\n        /// Stage local translation.";

fn rust_runtime_extension(
    source: &str,
    extension: &str,
    existing: [&str; 4],
    label: &str,
) -> Result<(usize, String)> {
    let runtime = include_str!("insertion/rust_runtime_entities.rs").replace("\r\n", "\n");
    let properties = RUNTIME_PROPERTIES.replace("\r\n", "\n");
    let component_start = properties
        .find(RUNTIME_COMPONENT_IMPORT)
        .expect("runtime component import");
    let transform_start = properties
        .find(RUNTIME_TRANSFORM_SETTERS)
        .expect("runtime transform setters");
    let previous_properties = [
        &properties[..transform_start],
        &properties[..component_start],
    ];
    let adds_properties = extension == RUNTIME_PROPERTIES;
    let includes_properties = existing.contains(&RUNTIME_PROPERTIES);
    let extension = extension.replace("\r\n", "\n");
    let prefix = runtime
        .strip_suffix("}\n")
        .expect("runtime entities module");
    if !Language::has_rust_declaration(source, "runtime_entities") {
        return Ok((source.len(), format!("{prefix}\n{extension}}}\n")));
    }
    let existing = existing.map(|item| item.replace("\r\n", "\n"));
    let existing = existing.each_ref().map(String::as_str);
    if adds_properties {
        for previous in previous_properties {
            if let Some(offset) = runtime_module_end(source, prefix, existing, Some(previous)) {
                return Ok((offset, properties[previous.len()..].into()));
            }
        }
    }
    let offset = runtime_module_end(source, prefix, existing, None)
        .or_else(|| {
            if !includes_properties {
                return None;
            }
            previous_properties.into_iter().find_map(|previous| {
                let existing =
                    existing.map(|part| if part == properties { previous } else { part });
                runtime_module_end(source, prefix, existing, None)
            })
        })
        .with_context(|| format!("Insert {label} with the generated runtime_entities helper."))?;
    Ok((offset, format!("\n{extension}")))
}

fn runtime_module_end(
    source: &str,
    prefix: &str,
    existing: [&str; 4],
    required: Option<&str>,
) -> Option<usize> {
    let source_lf = source.replace("\r\n", "\n");
    let parts = existing.map(|part| format!("\n{part}"));
    let required = required.map(|part| format!("\n{part}"));
    for (start, _) in source_lf.match_indices(prefix) {
        let body = &source_lf[start + prefix.len()..];
        let mut rest = body;
        let mut parts = parts.each_ref().map(|part| Some(part.as_str()));
        let mut required = required.as_deref();
        let mut after_required = None;
        loop {
            if let Some(after) = required.and_then(|part| rest.strip_prefix(part)) {
                required = None;
                after_required = Some(after);
                rest = after;
            } else if let Some((part, after)) = parts
                .iter_mut()
                .find_map(|part| rest.strip_prefix((*part)?).map(|after| (part, after)))
            {
                *part = None;
                rest = after;
            } else {
                break;
            }
        }
        if required.is_some() || !rest.starts_with('}') {
            continue;
        }
        let module_len = prefix.len() + (body.len() - rest.len()) + 1;
        let module = &source_lf[start..start + module_len];
        if let Some(offset) = generated_module_end(source, module) {
            let tail = after_required.map_or("", |after| &after[..after.len() - rest.len()]);
            return Some(if source[..offset].ends_with(tail) {
                offset - tail.len()
            } else {
                offset - tail.replace('\n', "\r\n").len()
            });
        }
    }
    None
}

fn rust_entity_reference_snippet(source: &str) -> Result<(usize, String)> {
    let helper = include_str!("insertion/rust_entity_references.rs");
    if !Language::has_rust_declaration(source, "entities") {
        return Ok((source.len(), helper.into()));
    }

    const NATIVE_IMPORTS: &str = concat!(
        "\n    #[link(wasm_import_module = \"zeph_entity_refs_v1\")]\n",
        "    unsafe extern \"C\" {\n        fn resolve_native("
    );
    const TEXT_IMPORT: &str = concat!(
        "\n    #[link(wasm_import_module = \"zeph_entity_refs_v1\")]\n",
        "    unsafe extern \"C\" {\n        fn read_native_text("
    );
    let end = helper.trim_end().len() - 1;
    for (marker, label) in [
        (TEXT_IMPORT, "text import"),
        (NATIVE_IMPORTS, "component field imports"),
    ] {
        let start = helper.find(marker).expect(label);
        let previous = format!("{}}}", &helper[..start]);
        if let Some(offset) = generated_module_end(source, &previous) {
            return Ok((offset, helper[start..end].into()));
        }
    }
    anyhow::bail!("This script already has a declaration named entities.")
}

#[cfg(feature = "wasm")]
fn generated_module_end(source: &str, legacy: &str) -> Option<usize> {
    const MARKER: &str = "__zeph_existing_script_helper";
    if source.contains(MARKER) {
        return None;
    }
    let crlf = legacy.replace('\n', "\r\n");
    for (offset, helper) in source
        .match_indices(legacy)
        .chain(source.match_indices(&crlf))
    {
        let end = offset + helper.len();
        let mut marked = source.to_owned();
        marked.replace_range(offset..end, &format!("mod {MARKER} {{}}"));
        if syn::parse_file(&marked).is_ok_and(|file| {
            file.items
                .iter()
                .any(|item| matches!(item, syn::Item::Mod(module) if module.ident == MARKER))
        }) {
            return Some(end - 1);
        }
    }
    None
}

#[cfg(not(feature = "wasm"))]
fn generated_module_end(_: &str, _: &str) -> Option<usize> {
    None
}

#[cfg(feature = "wasm")]
fn has_generated_entity_properties_module(source: &str, generated: &str) -> bool {
    const MODULE: &str = "__zeph_existing_entity_properties";
    let source = source.replace("\r\n", "\n");
    let generated = generated.trim_end();
    if source.contains(MODULE) || !source.contains(generated) {
        return false;
    }
    // Mark the exact helper before parsing so nested and commented copies cannot qualify.
    let marked = source.replace(generated, &format!("mod {MODULE} {{}}"));
    syn::parse_file(&marked).is_ok_and(|file| {
        file.items
            .iter()
            .any(|item| matches!(item, syn::Item::Mod(module) if module.ident == MODULE))
    })
}

#[cfg(not(feature = "wasm"))]
fn has_generated_entity_properties_module(_: &str, _: &str) -> bool {
    false
}

fn entity_hook(properties: &ScriptProperties) -> String {
    let mut hook = "type Actor = { id: number, x: number, y: number, z: number }\n".to_owned();
    let settings = if properties.fields().is_empty() {
        ""
    } else {
        hook.push_str("type Settings = {\n");
        for field in properties.fields() {
            let kind = match field.kind {
                PropertyKind::Toggle => "boolean",
                PropertyKind::String => "string",
                PropertyKind::Entity | PropertyKind::Asset | PropertyKind::Prefab => "string?",
                PropertyKind::Vector3 => "{ x: number, y: number, z: number }",
                _ => "number",
            };
            // String keys remain usable for properties whose names are Luau keywords.
            hook.push_str(&format!("    [\"{}\"]: {kind},\n", field.name));
        }
        hook.push_str("}\n");
        ", settings: Settings"
    };
    hook.push_str(&format!("\nreturn function(tick: number, actors: {{Actor}}, speed: number{settings}): {{{{number}}}}\n    return {{}}\nend\n"));
    hook
}

impl ScriptEditor {
    pub(super) fn show_insert_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.insertion else {
            return;
        };
        let Some(open) = self.active.and_then(|index| self.documents.get_mut(index)) else {
            self.insertion = None;
            return;
        };
        if open.revision != dialog.revision {
            self.insertion = None;
            return;
        }
        let bracket_colors = if open.is_luau() {
            &self.language
        } else {
            &self.rust_language
        }
        .bracket_colors
        .unwrap_or(true);
        let response = egui::Modal::new(egui::Id::new("insert-script-code"))
            .show(ctx, |ui| dialog.show(ui, &open.text, bracket_colors));
        let should_close = response.inner.is_none() && response.should_close();
        let insertion = response.inner;
        if let Some((offset, text)) = insertion {
            let language = if open.is_luau() {
                &mut self.language
            } else {
                &mut self.rust_language
            };
            language.insert_source(ctx, open, offset, &text);
            self.focus_source = true;
            self.insertion = None;
        } else if should_close {
            self.insertion = None;
            self.focus_source = true;
        }
    }
}

#[cfg(test)]
mod tests;
