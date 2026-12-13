use eframe::egui;
use zeph_render::{RuntimeUiMode, Scene, editing::RuntimeUiEdit};
use zeph_ui::{Document, Layer, MAX_PAGES};

use super::{PanelAction, inspector};
use crate::editor::workbench_inspector::{PropertyRowOptions, property_row_with};

#[derive(Default)]
pub(super) struct Draft {
    name: String,
    copy_name: String,
}

pub(super) fn layers(document: &Document) -> impl Iterator<Item = Layer> + '_ {
    Layer::BUILTIN
        .into_iter()
        .filter(move |&layer| show_system_page(document, layer))
        .chain(document.named_pages())
}

pub(super) fn empty_system_pages(document: &Document) -> impl Iterator<Item = Layer> + '_ {
    Layer::BUILTIN
        .into_iter()
        .filter(move |&layer| !show_system_page(document, layer))
}

fn show_system_page(document: &Document, layer: Layer) -> bool {
    !matches!(document.startup_layer, Layer::Named(_))
        || layer == Layer::Hud
        || document
            .layers
            .iter()
            .any(|configured| configured.layer == layer)
        || document.nodes.iter().any(|node| node.layer == Some(layer))
}

fn startup_layers(document: &Document) -> impl Iterator<Item = Layer> + '_ {
    layers(document).filter(|layer| {
        matches!(layer, Layer::Hud | Layer::Named(_))
            || *layer == Layer::Pause
                && document.nodes.iter().any(|node| node.layer == Some(*layer))
    })
}

pub(super) fn scene_startup(
    ui: &mut egui::Ui,
    scene: &Scene,
    document: &Document,
) -> Option<PanelAction> {
    let current = scene.runtime_ui_startup_page();
    if scene.runtime_ui_mode() == RuntimeUiMode::Inherit {
        let startup = current.unwrap_or(document.startup_layer);
        ui.label(format!(
            "This scene starts on {}",
            inspector::layer_label(startup)
        ));
        return super::attachment::local_binding_hint(ui);
    }
    let mut startup = current;
    property_row_with(
        ui,
        "This scene starts on",
        PropertyRowOptions {
            help: Some("Changes apply only to this scene."),
            ..Default::default()
        },
        |ui, label| {
            let subject = startup.map_or_else(
                || {
                    format!(
                        "Document default ({})",
                        inspector::layer_label(document.startup_layer)
                    )
                },
                inspector::layer_label,
            );
            inspector::selector(ui, "runtime-ui-scene-startup", label.id, subject, |ui| {
                ui.selectable_value(&mut startup, None, "Document default");
                for layer in startup_layers(document).filter(|layer| document.can_start_at(*layer))
                {
                    ui.selectable_value(&mut startup, Some(layer), inspector::layer_label(layer));
                }
            });
        },
    );
    (startup != current).then_some(PanelAction::SceneStartup(startup))
}

impl Draft {
    pub(super) fn controls(
        &mut self,
        ui: &mut egui::Ui,
        document: &Document,
        page: Layer,
    ) -> Option<PanelAction> {
        let mut startup = document.startup_layer;
        property_row_with(
            ui,
            "Document startup page",
            PropertyRowOptions {
                help: Some(
                    "Default for every scene using this document without a startup page override.",
                ),
                ..Default::default()
            },
            |ui, label| {
                inspector::selector(
                    ui,
                    "runtime-ui-startup",
                    label.id,
                    inspector::layer_label(startup),
                    |ui| {
                        for layer in startup_layers(document) {
                            ui.selectable_value(&mut startup, layer, inspector::layer_label(layer));
                        }
                    },
                );
            },
        );
        if startup != document.startup_layer {
            return Some(PanelAction::Edit(RuntimeUiEdit::SetStartupLayer {
                layer: startup,
            }));
        }

        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(document.named_pages().count() < MAX_PAGES, |ui| {
                if let Some(page) =
                    page_menu(ui, document, "Add page", "Create page", &mut self.name)
                {
                    action = Some(PanelAction::Edit(RuntimeUiEdit::AddPage { page }));
                }
                if matches!(page, Layer::Named(_))
                    && let Some(copy) = page_menu(
                        ui,
                        document,
                        "Duplicate page…",
                        "Duplicate",
                        &mut self.copy_name,
                    )
                {
                    action = Some(PanelAction::Edit(RuntimeUiEdit::DuplicatePage {
                        source: page,
                        page: copy,
                    }));
                }
            });
        });
        if action.is_some() {
            return action;
        }
        if matches!(page, Layer::Named(_)) {
            egui::CollapsingHeader::new("Page behavior").show(ui, |ui| {
                let initial = document
                    .layer_config(page)
                    .and_then(|config| config.policy)
                    .unwrap_or_else(|| page.default_policy());
                let mut policy = initial;
                ui.checkbox(&mut policy.capture_pointer, "Capture pointer");
                ui.checkbox(&mut policy.capture_navigation, "Capture gameplay input");
                policy.capture_gameplay = policy.capture_navigation;
                ui.checkbox(&mut policy.pause_simulation, "Pause simulation");
                if policy != initial {
                    action = Some(PanelAction::Edit(RuntimeUiEdit::SetPagePolicy {
                        page,
                        policy,
                    }));
                }
                if ui
                    .add_enabled(
                        page != startup,
                        egui::Button::new("Delete page and widgets"),
                    )
                    .clicked()
                {
                    action = Some(PanelAction::Edit(RuntimeUiEdit::DeletePage { page }));
                }
            });
        }
        action
    }
}

fn page_menu(
    ui: &mut egui::Ui,
    document: &Document,
    button: &str,
    confirm: &str,
    name: &mut String,
) -> Option<Layer> {
    let response = ui.button(button);
    egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let label = ui.label("Page ID");
            let field = ui
                .add(egui::TextEdit::singleline(name).desired_width(228.0))
                .labelled_by(label.id);
            name.make_ascii_lowercase();
            if response.clicked() {
                field.request_focus();
            }
            let parsed = Layer::named(name.trim()).and_then(|page| {
                anyhow::ensure!(!document.has_layer(page), "Page already exists");
                Ok(page)
            });
            if !name.is_empty()
                && let Err(error) = &parsed
            {
                ui.colored_label(ui.visuals().error_fg_color, error.to_string());
            }
            let submit = ui
                .add_enabled(parsed.is_ok(), egui::Button::new(confirm))
                .clicked()
                || field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if submit && let Ok(page) = parsed {
                name.clear();
                ui.close();
                return Some(page);
            }
            None
        })
        .and_then(|popup| popup.inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_startup_lists_configured_system_pages_and_keeps_empty_ones_available() {
        let document = Document::from_json(
            br#"{
            "schema_version":3,"startup_layer":"title",
            "layers":[{"layer":"title"},{"layer":"credits"}],
            "nodes":[{"id":1,"layer":"settings"}]
        }"#,
        )
        .unwrap();
        assert_eq!(
            layers(&document)
                .map(|layer| layer.as_str().to_owned())
                .collect::<Vec<_>>(),
            ["hud", "settings", "title", "credits"]
        );
        assert_eq!(
            empty_system_pages(&document).collect::<Vec<_>>(),
            [Layer::Pause, Layer::Confirm]
        );
    }
}
