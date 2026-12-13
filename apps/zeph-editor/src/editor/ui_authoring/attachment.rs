use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{Project, RuntimeUiMode, Scene, editing::EditCommand};

use super::{Editor, PanelAction};

pub(in crate::editor) fn summary(scene: &Scene) -> String {
    let document = scene.runtime_ui_id();
    match (scene.runtime_ui_mode(), document) {
        (RuntimeUiMode::Inherit, Some(id)) => format!("Project Default UI ({id})"),
        (RuntimeUiMode::Inherit, None) => "Project Default UI (none set)".into(),
        (RuntimeUiMode::Override, Some(id)) => format!("Scene UI attachment ({id})"),
        _ => "No UI".into(),
    }
}

pub(in crate::editor) fn document_scenes<'a>(
    project: &'a Project,
    document: &'a AssetId,
) -> impl Iterator<Item = &'a Scene> + Clone {
    project
        .scenes
        .iter()
        .filter(move |scene| scene.runtime_ui_id() == Some(document))
}

pub(in crate::editor) fn document_is_shared(
    project: &Project,
    document: &AssetId,
    uses: usize,
) -> bool {
    uses > 1 || project.default_runtime_ui_id() == Some(document)
}

pub(super) fn local_binding_hint(ui: &mut egui::Ui) -> Option<PanelAction> {
    ui.button("Use scene attachment")
        .on_hover_text("Use this scene's own attachment and startup settings.")
        .clicked()
        .then_some(PanelAction::UseLocalOverride)
}

impl Editor {
    pub(in crate::editor) fn scene_ui_settings(&mut self, ui: &mut egui::Ui) {
        let project = self.session.project();
        let Ok(index) = project.scene_index(Some(&self.selected)) else {
            return;
        };
        let scene = &project.scenes[index];
        let current = scene.runtime_ui_mode();
        let can_override =
            scene.has_runtime_ui_override() || project.default_runtime_ui_id().is_some();
        let editable = self.scene_navigation_enabled();
        let label = ui.label("Mode");
        let mut mode = current;
        ui.add_enabled_ui(editable, |ui| {
            egui::ComboBox::from_id_salt("scene-runtime-ui-mode")
                .selected_text(mode_label(current))
                .show_ui(ui, |ui| {
                    for option in [
                        RuntimeUiMode::Inherit,
                        RuntimeUiMode::Override,
                        RuntimeUiMode::Disabled,
                    ] {
                        ui.add_enabled_ui(
                            option != RuntimeUiMode::Override || can_override,
                            |ui| {
                                ui.selectable_value(&mut mode, option, mode_label(option));
                            },
                        );
                    }
                })
                .response
                .labelled_by(label.id);
        });
        if current != RuntimeUiMode::Disabled {
            ui.weak(summary(scene));
        }
        if !can_override {
            ui.weak("Open UI Design to attach a UI document to this scene.");
        }
        if mode != current && self.finish_ui_widget_input(ui.ctx()) {
            self.execute(EditCommand::SetSceneRuntimeUiMode {
                scene: self.selected.clone(),
                mode,
            });
        }
    }
}

fn mode_label(mode: RuntimeUiMode) -> &'static str {
    match mode {
        RuntimeUiMode::Inherit => "Use project default",
        RuntimeUiMode::Override => "Use scene attachment",
        RuntimeUiMode::Disabled => "No UI",
    }
}
