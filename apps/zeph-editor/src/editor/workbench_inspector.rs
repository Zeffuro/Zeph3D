use std::{fmt::Debug, hash::Hash};

use eframe::egui::{self, RichText};

use super::{
    Editor,
    entities::{AnimationAssets, InspectorAssets, ScriptDetails},
    scene_entities, theme,
};

pub(super) fn inspector_identity(
    ui: &mut egui::Ui,
    name: &str,
    stable_id: &str,
    id_hover: &str,
    selection_summary: Option<&str>,
    previewing: bool,
) {
    ui.add(egui::Label::new(RichText::new(name).heading()).truncate())
        .on_hover_text(name);
    ui.horizontal(|ui| {
        let identity = match selection_summary {
            Some(summary) => RichText::new(summary).weak(),
            None => RichText::new(stable_id)
                .monospace()
                .color(theme::accent(ui)),
        };
        ui.add(egui::Label::new(identity).truncate())
            .on_hover_text(id_hover);
        if previewing {
            ui.colored_label(theme::editing(ui), "Preview");
        }
    });
}

pub(super) fn inspector_toolbar<T>(
    ui: &mut egui::Ui,
    id_salt: impl Hash + Debug,
    filter: &mut String,
    editable: bool,
    action_width: f32,
    action: impl FnOnce(&mut egui::Ui) -> T,
) -> T {
    let available = ui.available_width();
    let mut bounds = ui.available_rect_before_wrap();
    let search_width = available - action_width - ui.spacing().item_spacing.x;
    let (layout, search_width) = if search_width >= 124.0 {
        bounds.set_height(ui.spacing().interact_size.y);
        (
            egui::Layout::left_to_right(egui::Align::Center),
            search_width,
        )
    } else {
        (egui::Layout::top_down(egui::Align::Min), available)
    };
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt(id_salt)
            .max_rect(bounds)
            .layout(layout),
        |ui| {
            ui.add_enabled(
                editable,
                egui::TextEdit::singleline(filter)
                    .id_salt("inspector-search")
                    .hint_text("Search properties")
                    .desired_width(search_width),
            );
            action(ui)
        },
    )
    .inner
}

pub(super) fn inspector_button_width(ui: &egui::Ui, label: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text_width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, egui::Color32::WHITE)
        .size()
        .x;
    (text_width.ceil() + 2.0 * ui.spacing().button_padding.x).max(ui.spacing().interact_size.x)
}

pub(super) fn matches_property_filter(filter: &str, labels: &[&str]) -> bool {
    filter.split_whitespace().all(|word| {
        labels
            .iter()
            .any(|label| label.to_lowercase().contains(word))
    })
}

pub(super) fn property_section<T>(
    ui: &mut egui::Ui,
    title: &str,
    default_open: bool,
    searching: bool,
    contents: impl FnOnce(&mut egui::Ui) -> T,
) -> Option<T> {
    if searching {
        return Some(
            ui.push_id(("property-result", title), |ui| {
                ui.strong(title);
                contents(ui)
            })
            .inner,
        );
    }
    let response = egui::CollapsingHeader::new(title)
        .default_open(default_open)
        .show(ui, contents);
    if response.header_response.changed() {
        return None;
    }
    response.body_returned
}

pub(super) fn property_row<T>(
    ui: &mut egui::Ui,
    title: &str,
    contents: impl FnOnce(&mut egui::Ui, egui::Id) -> T,
) -> T {
    let wide = ui.available_width() >= 230.0;
    ui.push_id(title, |ui| {
        if wide {
            ui.horizontal_top(|ui| {
                let label = ui
                    .add_sized(
                        [108.0, ui.spacing().interact_size.y],
                        egui::Label::new(title).truncate(),
                    )
                    .on_hover_text(title);
                ui.vertical(|ui| contents(ui, label.id)).inner
            })
            .inner
        } else {
            let label = ui.label(title);
            contents(ui, label.id)
        }
    })
    .inner
}

impl Editor {
    pub(super) fn inspector_header(&mut self, ui: &mut egui::Ui) {
        let mode = self.inspector_mode();
        if let Some(scene) = scene_entities(&self.session, &self.selected) {
            let (selected, add) = self.entities.inspector_header(
                ui,
                &self.selected,
                scene,
                mode,
                !self.play.active(),
            );
            if let Some(add) = add {
                self.execute(add);
            }
            if selected {
                ui.separator();
                return;
            }
        }
        let project = self.session.project();
        let Ok(index) = project.scene_index(Some(&self.selected)) else {
            return;
        };
        let title = &project.scenes[index].title;
        ui.add(egui::Label::new(RichText::new(title).heading()).truncate())
            .on_hover_text(title);
        ui.weak("Scene properties");
        ui.separator();
    }

    pub(super) fn inspector(&mut self, ui: &mut egui::Ui) {
        ui.visuals_mut().indent_has_left_vline = false;
        if let Some(scene) = scene_entities(&self.session, &self.selected) {
            let mode = self.inspector_mode();
            let script_details = self.document.as_ref().map(|_| {
                let play = self
                    .play
                    .session
                    .as_ref()
                    .zip(self.entities.selected())
                    .filter(|_| self.entities.selection_count() == 1);
                ScriptDetails {
                    assets: &self.assets,
                    luau_fault: play
                        .and_then(|(play, entity)| play.renderer.entity_script_fault(entity)),
                    wasm_fault: play
                        .and_then(|(play, entity)| play.renderer.entity_wasm_fault(entity)),
                }
            });
            let edit = self.entities.inspector(
                ui,
                &self.selected,
                scene,
                InspectorAssets {
                    project: Some(self.session.project()),
                    project_root: self.document.as_ref().map(super::Document::root),
                    meshes: self.assets.meshes(),
                    scripts: self.document.as_ref().map(|_| self.assets.scripts()),
                    plugins: self.document.as_ref().map(|_| self.assets.plugins()),
                    script_details,
                    materials: self.session.project().materials(),
                    extensions: Some(self.extensions.registry()),
                    animation: Some(AnimationAssets {
                        catalog: self.assets.animations(),
                        project: self.session.project(),
                        revision: self.session.revision(),
                    }),
                },
                mode,
            );
            self.update_inspector(edit);
            if self.entities.selected().is_some() {
                self.placed_camera_inspector(ui);
                self.attached_light_inspector(ui);
                if self.selected_particle_emitter().is_some() {
                    self.particle_settings(ui);
                } else if self.entities.selection_count() != 1
                    || (!self.play.active() && !self.session.has_active_transaction())
                {
                    self.particle_draft = Default::default();
                }
                self.extension_inspector(ui);
                self.runtime_components_inspector(ui);
                return;
            }
        } else {
            self.cancel_inspector_gesture();
        }
        self.scene_properties(ui);
    }

    pub(super) fn scene_settings_panel(&mut self, ui: &mut egui::Ui) {
        ui.visuals_mut().indent_has_left_vline = false;
        let project = self.session.project();
        let Ok(index) = project.scene_index(Some(&self.selected)) else {
            return;
        };
        let title = &project.scenes[index].title;
        ui.add(egui::Label::new(RichText::new(title).heading()).truncate())
            .on_hover_text(title);
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_enabled_ui(
                !self.play.active() && !self.session.has_active_transaction(),
                |ui| self.scene_settings_contents(ui),
            );
        });
    }
}
