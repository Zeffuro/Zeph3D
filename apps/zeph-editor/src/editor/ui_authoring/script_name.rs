use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{RuntimeUiMode, Scene, valid_script_widget_name};
use zeph_ui::WidgetId;

use super::{PanelAction, attachment, inspector::Sections};
use crate::editor::workbench_inspector::property_row;

const NAME_HELP: &str = "Start with a lowercase letter. Use up to 64 lowercase letters, digits, hyphens or underscores. Clear the field to remove the name.";
const NAME_SCOPE: &str = "Script names apply only to this scene.";
const INHERITED_NAME_SCOPE: &str = "Script names come from Project Default UI.";

#[derive(Default)]
pub(super) struct Draft(Option<Field>);

struct Field {
    scene: String,
    document: AssetId,
    widget: WidgetId,
    saved: String,
    text: String,
    input: Option<egui::Id>,
    pending: bool,
    error: Option<String>,
}

impl Draft {
    pub(super) fn sync(&mut self, scene: &Scene, document: &AssetId, widget: WidgetId) {
        if scene.entities().is_none() || scene.runtime_ui_mode() != RuntimeUiMode::Override {
            self.0 = None;
            return;
        }
        let saved = scene.script_widget_name(widget).unwrap_or_default();
        if self.0.as_ref().is_none_or(|field| {
            field.scene != scene.id
                || &field.document != document
                || field.widget != widget
                || field.saved != saved
        }) {
            self.0 = Some(Field {
                scene: scene.id.clone(),
                document: document.clone(),
                widget,
                saved: saved.into(),
                text: saved.into(),
                input: None,
                pending: false,
                error: None,
            });
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        sections: &mut Sections<'_>,
        scene: &Scene,
        widget: WidgetId,
    ) -> Option<PanelAction> {
        scene.entities()?;
        let saved = scene.script_widget_name(widget);
        sections
            .show(
                ui,
                "Scripting",
                saved.is_some(),
                &["script name", "widget target"],
                |ui| {
                    if scene.runtime_ui_mode() == RuntimeUiMode::Inherit {
                        ui.weak(INHERITED_NAME_SCOPE);
                        property_row(ui, "Script name", |ui, _| {
                            ui.label(saved.unwrap_or("None"));
                        });
                        return attachment::local_binding_hint(ui);
                    }
                    if let Some(field) = &mut self.0 {
                        ui.weak(NAME_SCOPE);
                        field.show(ui);
                    }
                    None
                },
            )
            .flatten()
    }

    pub(super) fn error(&self) -> Option<&str> {
        let field = self.0.as_ref()?;
        field.error.as_deref().or_else(|| {
            (!field.text.is_empty() && !valid_script_widget_name(&field.text)).then_some(NAME_HELP)
        })
    }

    pub(super) fn set_error(&mut self, error: String) {
        if let Some(field) = &mut self.0 {
            field.error = Some(error);
        }
    }

    pub(super) fn observe_blur(&mut self, ctx: &egui::Context) {
        if let Some(field) = &mut self.0
            && let Some(input) = field.input
            && (!ctx.input(|input| input.focused) || !ctx.memory(|memory| memory.has_focus(input)))
        {
            ctx.memory_mut(|memory| memory.surrender_focus(input));
            field.input = None;
            field.pending = true;
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.0.as_ref().is_some_and(|field| field.pending)
    }

    pub(super) fn has_uncommitted_text(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|field| field.text != field.saved)
    }

    pub(super) fn take_text(
        &mut self,
        ctx: &egui::Context,
        finish: bool,
    ) -> Result<Option<String>, ()> {
        let Some(field) = &mut self.0 else {
            return Ok(None);
        };
        if !std::mem::take(&mut field.pending) && !finish {
            return Ok(None);
        }
        if let Some(input) = field.input.take() {
            ctx.memory_mut(|memory| memory.surrender_focus(input));
        }
        if field.text == field.saved {
            return Ok(None);
        }
        if !field.text.is_empty() && !valid_script_widget_name(&field.text) {
            field.error = Some(format!("Invalid script name. {NAME_HELP}"));
            return Err(());
        }
        Ok(Some(field.text.clone()))
    }
}

impl Field {
    fn show(&mut self, ui: &mut egui::Ui) {
        let id = ui.make_persistent_id((
            "script-widget-name",
            &self.scene,
            &self.document,
            self.widget,
        ));
        if self.input == Some(id) && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.text.clone_from(&self.saved);
            self.error = None;
            self.pending = false;
            ui.memory_mut(|memory| memory.surrender_focus(id));
        }
        let response = property_row(ui, "Script name", |ui, row| {
            ui.add(
                egui::TextEdit::singleline(&mut self.text)
                    .id(id)
                    .hint_text("e.g. health-bar")
                    .char_limit(128),
            )
            .labelled_by(row)
            .on_hover_text(NAME_HELP)
        });
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_description(format!("{NAME_SCOPE} {NAME_HELP}"));
        });
        if response.changed() {
            self.error = None;
        }
        self.pending |= response.lost_focus()
            || self
                .input
                .is_some_and(|input| !ui.memory(|memory| memory.has_focus(input)));
        self.input = response.has_focus().then_some(id);
    }
}
