use anyhow::{Context, Result};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    editing::{EditCommand, EntityPropertyEdit},
    project_shaders::{self, Binding, Override, ParameterValue},
};

use super::{
    Document, Editor,
    assets::{AssetPicker, BrowserKind},
};

#[derive(Default)]
pub(super) struct EditorState {
    create: Option<String>,
    picker: AssetPicker,
}

impl Editor {
    pub(super) fn project_shader_assets(&mut self, ui: &mut egui::Ui) {
        if self.document.is_none() {
            return;
        }
        ui.horizontal(|ui| {
            if ui.button("New Surface Shader…").clicked() {
                self.project_shader.create = Some("harbor-ink".to_owned());
            }
            if let Some(id) = self.assets.selected_shader().cloned()
                && ui.button("Edit Shader Source").clicked()
            {
                self.report_shader_result(|editor| editor.open_project_shader(id));
            }
        });
    }

    pub(super) fn project_shader_inspector(&mut self, ui: &mut egui::Ui) {
        if self.document.is_none() || self.entities.selection_count() != 1 {
            return;
        }
        let project = self.session.project();
        let Ok(scene_index) = project.scene_index(Some(&self.selected)) else {
            return;
        };
        let scene = &project.scenes[scene_index];
        let Some(entity) = self.entities.selected().and_then(|id| {
            scene
                .entities()?
                .entities
                .iter()
                .find(|entity| entity.id == id)
        }) else {
            return;
        };
        if !entity
            .visual
            .as_ref()
            .is_some_and(project_shaders::supports_visual)
        {
            return;
        }
        let entity_id = entity.id.clone();
        let current = entity.components.project_shader();
        let current_id = current.map(|binding| &binding.shader);
        let mut edit = None;
        let mut open = None;
        let editable = self.scene_navigation_enabled();
        ui.collapsing("Surface Shader", |ui| {
            if !project_shaders::supports_scene(scene) {
                ui.weak("Available in Standard streamed entity scenes.");
            }
            ui.add_enabled_ui(editable, |ui| {
                let id = ui.id().with("project-surface-asset");
                let mut selected = current_id.cloned();
                let field = egui::ComboBox::from_id_salt(id)
                    .width(ui.available_width().min(260.0))
                    .selected_text(current_id.map_or("Built-in surface", AssetId::as_str))
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_value(&mut selected, None, "Built-in surface")
                            .clicked()
                        {
                            ui.close();
                        }
                        if let Some(shader) = self.project_shader.picker.choose(
                            ui,
                            self.assets.shaders(),
                            current_id,
                            "surface shaders",
                        ) {
                            selected = Some(shader);
                        }
                    });
                let root = self.document.as_ref().map(Document::root);
                if let Some(shader) = AssetPicker::drop_on(ui, &field.response, root, |drop| {
                    drop.kind == BrowserKind::Shader
                        && self.assets.shaders().binary_search(&drop.id).is_ok()
                }) {
                    selected = Some(shader);
                }
                if selected.as_ref() != current_id {
                    edit = Some(selected.map(|shader| Binding {
                        shader,
                        parameters: Default::default(),
                    }));
                }
                if let Some(binding) = current {
                    if ui.button("Edit Shader Source").clicked() {
                        open = Some(binding.shader.clone());
                    }
                    if let Some(parameters) = project.project_shader_parameters(&binding.shader) {
                        let mut updated = binding.clone();
                        let mut changed = false;
                        for parameter in parameters {
                            let stored = binding.parameters.get(&parameter.name).copied();
                            let mut value = stored.map_or(parameter.default, ParameterValue::from);
                            if std::mem::discriminant(&value)
                                != std::mem::discriminant(&parameter.default)
                            {
                                value = parameter.default;
                            }
                            ui.push_id(&parameter.name, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(&parameter.name);
                                    if parameter_field(ui, &mut value) {
                                        changed = true;
                                        updated
                                            .parameters
                                            .insert(parameter.name.clone(), Override::from(value));
                                    }
                                    if stored.is_some() && ui.small_button("Reset").clicked() {
                                        changed = true;
                                        updated.parameters.remove(&parameter.name);
                                    }
                                });
                            });
                        }
                        if changed && edit.is_none() {
                            updated.parameters.retain(|name, value| {
                                parameters.iter().any(|parameter| {
                                    parameter.name == *name
                                        && std::mem::discriminant(&parameter.default)
                                            == std::mem::discriminant(&ParameterValue::from(*value))
                                })
                            });
                            edit = Some(Some(updated));
                        }
                    }
                }
            });
        });
        if let Some(binding) = edit {
            self.report_shader_result(|editor| {
                if let Some(binding) = &binding
                    && editor
                        .session
                        .project()
                        .project_shader_parameters(&binding.shader)
                        .is_none()
                {
                    let root = editor
                        .document
                        .as_ref()
                        .context("Open a project first")?
                        .root();
                    editor.session.load_project_shader(root, &binding.shader)?;
                }
                editor.execute(EditCommand::SetEntityProperty {
                    scene: editor.selected.clone(),
                    entities: vec![entity_id],
                    property: EntityPropertyEdit::ProjectShader {
                        value: binding.map(Box::new),
                    },
                });
                Ok(())
            });
        }
        if let Some(id) = open {
            self.report_shader_result(|editor| editor.open_project_shader(id));
        }
    }

    fn open_project_shader(&mut self, id: AssetId) -> Result<()> {
        self.script_editor.open(&self.assets, id)
    }

    pub(super) fn project_shader_window(&mut self, context: &egui::Context) {
        if let Some(name) = &mut self.project_shader.create {
            let mut create = false;
            let mut visible = true;
            egui::Window::new("New Surface Shader")
                .open(&mut visible)
                .show(context, |ui| {
                    ui.label("Asset name");
                    ui.text_edit_singleline(name);
                    create = ui.button("Create").clicked();
                });
            let created = if create {
                let name = name.trim().to_owned();
                self.report_shader_result(|editor| {
                    editor.create_unattached_script(&name, super::script_editor::SourceKind::Wgsl)
                })
            } else {
                false
            };
            if created || !visible {
                self.project_shader.create = None;
            }
        }
    }

    fn report_shader_result(&mut self, operation: impl FnOnce(&mut Self) -> Result<()>) -> bool {
        if let Err(error) = operation(self) {
            self.error = Some(format!("Surface Shader: {error:#}"));
            false
        } else {
            true
        }
    }
}

fn parameter_field(ui: &mut egui::Ui, value: &mut ParameterValue) -> bool {
    match value {
        ParameterValue::Float(value) => ui.add(egui::DragValue::new(value).speed(0.01)).changed(),
        ParameterValue::Bool(value) => ui.checkbox(value, "").changed(),
        ParameterValue::Color(value) => ui.color_edit_button_rgba_unmultiplied(value).changed(),
    }
}
