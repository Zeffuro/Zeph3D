use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::script_properties::{ScriptProperties, ScriptPropertyKind as PropertyKind};

use super::{ScriptEditor, language::Language};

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
    RustGameplay,
    RustUiWidgets,
}

pub(super) struct Dialog {
    revision: u64,
    rust: bool,
    action: Action,
    property: Property,
    property_to_read: String,
    error: Option<String>,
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
                ensure!(
                    Language::can_insert_hook(source),
                    "Insert the fixed-update hook before adding executable code."
                );
                let properties = ScriptProperties::parse(source)?;
                ensure!(
                    self.action != Action::SceneUpdate || properties.fields().is_empty(),
                    "Inspector properties belong to entity scripts."
                );
                let hook = if self.action == Action::EntityUpdate {
                    entity_hook(&properties)
                } else {
                    "type Actor = { id: number, x: number, y: number, z: number }\n\nreturn function(tick: number, actors: {Actor}): {{number}}\n    return {}\nend\n".to_owned()
                };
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
            | Action::RustGameplay
            | Action::RustUiWidgets => {
                let snippet = self.rust_snippet(source)?;
                let mut insertion = String::new();
                if !source.is_empty() {
                    if !source.ends_with('\n') {
                        insertion.push_str(newline);
                    }
                    insertion.push_str(newline);
                }
                insertion.push_str(&snippet.replace('\n', newline));
                (source.len(), insertion)
            }
        };
        ensure!(
            source.len() + insertion.len() <= zeph_asset::MAX_SCRIPT_SOURCE_BYTES,
            "The script would exceed the 64 KiB source limit"
        );
        Ok((offset, insertion))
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
            Action::RustGameplay => {
                ensure!(
                    !source.contains("zeph_gameplay_v1"),
                    "This script already has the gameplay variable imports."
                );
                Ok(include_str!("insertion/rust_gameplay.rs").into())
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
        let mut insertion = None;
        let response = egui::Modal::new(egui::Id::new("insert-script-code")).show(ctx, |ui| {
            ui.set_width(372.0);
            ui.heading("Insert script code");
            ui.horizontal_wrapped(|ui| {
                let actions: &[_] = if open.is_luau() {
                    &[
                        (Action::EntityUpdate, "Entity fixed update"),
                        (Action::SceneUpdate, "Scene fixed update"),
                    ]
                } else {
                    &[
                        (Action::RustUpdate, "Fixed-update module"),
                        (Action::RustPosition, "Read position"),
                        (Action::RustMove, "Move entity"),
                        (Action::RustReadProperty, "Read property"),
                        (Action::RustGameplay, "Gameplay variables"),
                        (Action::RustUiWidgets, "UI widget access"),
                    ]
                };
                for (action, label) in std::iter::once((Action::Property, "Inspector property"))
                    .chain(actions.iter().copied())
                {
                    if ui.selectable_value(&mut dialog.action, action, label).changed() {
                        dialog.error = None;
                    }
                }
            });
            let allowed = match dialog.action {
                Action::Property => {
                    dialog.property.show(ui, dialog.rust);
                    true
                }
                Action::EntityUpdate | Action::SceneUpdate => {
                    ui.label("Insert a fixed-update callback that holds the current position. Add your movement logic inside it.");
                    let allowed = Language::can_insert_hook(&open.text);
                    if !allowed {
                        ui.weak("Available in scripts that contain only comments and whitespace.");
                    }
                    allowed
                }
                _ => match if dialog.action == Action::RustReadProperty {
                    property_reader::pick(ui, &open.text, &mut dialog.property_to_read)
                } else {
                    dialog.rust_snippet(&open.text)
                } {
                    Ok(snippet) => {
                        if dialog.action == Action::RustGameplay {
                            ui.label("Use gameplay::integer, gameplay::toggle, or gameplay::text in your update. Declare variables in Scene Settings.");
                        }
                        if dialog.action == Action::RustUiWidgets {
                            ui.label("Read button signals with ui_widgets::activation_name. Use a widget's Inspector Script name with ui_widgets::set_enabled or ui_widgets::set_visible.");
                        }
                        egui::ScrollArea::vertical().max_height(145.0).show(ui, |ui| {
                            ui.monospace(snippet);
                        });
                        true
                    }
                    Err(error) => {
                        ui.weak(error.to_string());
                        false
                    }
                },
            };
            if let Some(error) = &dialog.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                if ui.add_enabled(allowed, egui::Button::new("Insert")).clicked() {
                    match dialog.proposal(&open.text) {
                        Ok(edit) => insertion = Some(edit),
                        Err(error) => dialog.error = Some(format!("{error:#}")),
                    }
                }
                if ui.button("Cancel").clicked() {
                    ui.close();
                }
            });
        });
        if let Some((offset, text)) = insertion {
            let language = if open.is_luau() {
                &mut self.language
            } else {
                &mut self.rust_language
            };
            language.insert_source(ctx, open, offset, &text);
            self.focus_source = true;
            self.insertion = None;
        } else if response.should_close() {
            self.insertion = None;
        }
    }
}

#[cfg(test)]
mod tests;
