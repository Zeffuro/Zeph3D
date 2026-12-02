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
    RustUpdate,
    RustPosition,
    RustMove,
    RustReadProperty,
    RustInputActions,
    RustOutline,
    RustEntityProperties,
    RustEntityReferences,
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
            Action::RustUpdate
            | Action::RustPosition
            | Action::RustMove
            | Action::RustReadProperty
            | Action::RustInputActions
            | Action::RustOutline
            | Action::RustEntityProperties
            | Action::RustEntityReferences
            | Action::RustGameplay
            | Action::RustGameplayCatalog
            | Action::RustUiWidgets => {
                let (offset, snippet) = if self.action == Action::RustEntityReferences {
                    rust_entity_reference_snippet(source)?
                } else {
                    (source.len(), self.rust_snippet(source)?)
                };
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
            Action::RustEntityReferences => {
                rust_entity_reference_snippet(source).map(|(_, text)| text)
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

fn rust_entity_reference_snippet(source: &str) -> Result<(usize, String)> {
    let helper = include_str!("insertion/rust_entity_references.rs");
    if !Language::has_rust_declaration(source, "entities") {
        return Ok((source.len(), helper.into()));
    }

    const NATIVE_IMPORTS: &str = concat!(
        "\n    #[link(wasm_import_module = \"zeph_entity_refs_v1\")]\n",
        "    unsafe extern \"C\" {\n        fn resolve_native("
    );
    let start = helper
        .find(NATIVE_IMPORTS)
        .expect("component field imports");
    let end = helper.trim_end().len() - 1;
    let legacy = format!("{}}}", &helper[..start]);
    let offset = legacy_entity_reference_end(source, &legacy)
        .context("This script already has a declaration named entities.")?;
    Ok((offset, helper[start..end].into()))
}

#[cfg(feature = "wasm")]
fn legacy_entity_reference_end(source: &str, legacy: &str) -> Option<usize> {
    const MARKER: &str = "__zeph_existing_entities";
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
fn legacy_entity_reference_end(_: &str, _: &str) -> Option<usize> {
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
                PropertyKind::Entity | PropertyKind::Asset => "string?",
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
