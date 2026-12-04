use std::{fmt::Debug, hash::Hash};

use eframe::egui::{self, RichText};
use zeph_asset::AssetId;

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
                let width = (ui.available_width() * 0.42).clamp(112.0, 170.0);
                let height = ui.spacing().interact_size.y;
                let label = ui
                    .allocate_ui_with_layout(
                        egui::vec2(width, height),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_width(width);
                            ui.set_min_height(height);
                            ui.add(egui::Label::new(title).truncate())
                        },
                    )
                    .inner;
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
    pub(super) fn can_begin_behavior_graph_binding(&self) -> bool {
        self.scene_navigation_enabled()
            && !self.ui_inspector_active()
            && scene_entities(&self.session, &self.selected)
                .and_then(|scene| self.entities.behavior_graph_target(scene))
                .is_some()
    }

    pub(super) fn begin_behavior_graph_binding(&mut self, graph: AssetId) -> bool {
        if !self.can_begin_behavior_graph_binding()
            || !self
                .session
                .project()
                .behavior_graphs()
                .contains_key(&graph)
        {
            return false;
        }
        let Some(entity) = self.entities.selected() else {
            return false;
        };
        let entity = entity.to_owned();
        self.entities
            .assign_behavior_graph(&self.selected, &entity, graph);
        true
    }

    pub(super) fn inspector_header(&mut self, ui: &mut egui::Ui) {
        if self.play.active() {
            self.prepare_play_hierarchy();
            self.play_inspector_header(ui);
            return;
        }
        let mode = self.inspector_mode();
        let project = self.session.project();
        let Ok(index) = project.scene_index(Some(&self.selected)) else {
            return;
        };
        let scene = &project.scenes[index];
        if let Some(entities) = scene.entities() {
            let (selected, add) = self.entities.inspector_header(
                ui,
                &self.selected,
                entities,
                mode,
                true,
                Some(project),
            );
            if let Some(add) = add {
                self.execute(add);
            }
            if selected {
                self.character_collider_inspector_action(ui);
                self.finish_marker_inspector_action(ui);
                ui.separator();
                return;
            }
        }
        let title = &self.session.project().scenes[index].title;
        ui.add(egui::Label::new(RichText::new(title).heading()).truncate())
            .on_hover_text(title);
        ui.weak("Scene properties");
        ui.separator();
    }

    pub(super) fn inspector(&mut self, ui: &mut egui::Ui) {
        self.prepare_play_hierarchy();
        if self.inspecting_spawned_entity() {
            return;
        }
        ui.visuals_mut().indent_has_left_vline = false;
        if !self.play.active() && self.inspecting_player() {
            self.character_controller_inspector(ui);
        }
        let mode = self.inspector_mode();
        let project = self.session.project();
        let (definition, hierarchy, renderer) = match self.play.session.as_mut() {
            Some(play) => (
                &project.scenes[play.scene],
                play.visiting_hierarchy
                    .as_deref_mut()
                    .unwrap_or(&mut self.entities),
                Some(&play.renderer),
            ),
            None => {
                let Ok(index) = project.scene_index(Some(&self.selected)) else {
                    return;
                };
                (&project.scenes[index], &mut self.entities, None)
            }
        };
        let visiting = definition.id != self.selected;
        if let Some(scene) = definition.entities() {
            let current = renderer
                .zip(hierarchy.selected())
                .filter(|_| hierarchy.selection_count() == 1);
            let script_details = self.document.as_ref().map(|_| ScriptDetails {
                assets: &self.assets,
                luau_fault: current
                    .and_then(|(renderer, entity)| renderer.entity_script_fault(entity)),
                wasm_fault: current
                    .and_then(|(renderer, entity)| renderer.entity_wasm_fault(entity)),
            });
            let edit = hierarchy.inspector(
                ui,
                &definition.id,
                scene,
                InspectorAssets {
                    project: Some(project),
                    project_root: self.document.as_ref().map(super::Document::root),
                    meshes: self.assets.meshes(),
                    textures: definition
                        .supports_entity_sprites()
                        .then_some(self.assets.textures()),
                    previews: (!self.extensions.current().hide_asset_thumbnails)
                        .then_some(&self.assets),
                    scripts: self.document.as_ref().map(|_| self.assets.scripts()),
                    plugins: self.document.as_ref().map(|_| self.assets.plugins()),
                    script_details,
                    materials: project.materials(),
                    extensions: Some(self.extensions.registry()),
                    animation: Some(AnimationAssets {
                        catalog: self.assets.animations(),
                        project,
                        revision: self.session.revision(),
                        playing: renderer.is_some(),
                    }),
                },
                mode,
            );
            if visiting {
                return;
            }
            self.update_inspector(edit);
            if self.entities.selected().is_some() {
                if self.play.active() && self.inspecting_player() {
                    self.character_controller_inspector(ui);
                }
                self.placed_camera_inspector(ui);
                self.attached_light_inspector(ui);
                self.project_shader_inspector(ui);
                if self.selected_particle_emitter().is_some() {
                    self.particle_settings(ui);
                } else if self.entities.selection_count() != 1
                    || (!self.play.active() && !self.session.has_active_transaction())
                {
                    self.particle_draft = Default::default();
                }
                self.extension_inspector(ui);
                return;
            }
        } else {
            self.cancel_inspector_gesture();
        }
        if !visiting {
            self.scene_properties(ui);
        }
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
