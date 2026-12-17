use anyhow::{Result, ensure};
use eframe::egui::{self, containers::menu};
use zeph_render::LightingView;

use super::Editor;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Scene,
    Motion,
    Lighting(LightingView),
}

use LightingView::*;
use View::{Lighting, Motion, Scene};

const SURFACES: &[LightingView] = &[Normals, LinearDepth, AmbientOcclusion];
const LIGHTS: &[LightingView] = &[
    Environment,
    LocalLights,
    LocalShadows,
    Shadow,
    ShadowCascades,
];
const COLOR: &[LightingView] = &[Linear, Fog, Bloom, Ungraded, Lit];

impl View {
    fn label(self) -> &'static str {
        match self {
            Scene => "Scene default",
            Motion => "Motion vectors",
            Lighting(Normals) => "World normals",
            Lighting(LinearDepth) => "Linear depth",
            Lighting(AmbientOcclusion) => "Ambient occlusion",
            Lighting(Environment) => "Environment",
            Lighting(LocalLights) => "Local lights",
            Lighting(LocalShadows) => "Local shadows",
            Lighting(Shadow) => "Shadow depth",
            Lighting(ShadowCascades) => "Cascade zones",
            Lighting(Linear) => "Linear color",
            Lighting(Fog) => "Fog",
            Lighting(Bloom) => "Bloom",
            Lighting(Ungraded) => "Before grading",
            Lighting(Lit) => "Lit",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Scene => "Clear lighting and motion diagnostics. Keep camera display and overlays.",
            Motion => "Gray is still. Red and green show motion. Magenta marks rejected history.",
            Lighting(Normals) => "Surface orientation in world space, encoded as RGB.",
            Lighting(LinearDepth) => "Distance along the camera's viewing direction.",
            Lighting(AmbientOcclusion) => "Darker areas receive more ambient occlusion.",
            Lighting(Environment) => "Lighting from the environment alone.",
            Lighting(LocalLights) => "The contribution from point and spot lights.",
            Lighting(LocalShadows) => "Shadowing from local lights.",
            Lighting(Shadow) => "Inspect the directional light's shadow map.",
            Lighting(ShadowCascades) => "See where directional shadow cascades switch.",
            Lighting(Linear) => "Linear light clamped to the display range before tone mapping.",
            Lighting(Fog) => "Inspect the fog factor across the scene.",
            Lighting(Bloom) => "Isolate the glow from bright areas.",
            Lighting(Ungraded) => "Inspect the image before color grading.",
            Lighting(Lit) => "Force the lit render even if the scene defaults to normals.",
        }
    }
}

impl Editor {
    fn diagnostic_view(&self) -> View {
        // A lighting override can reject the requested motion pass.
        if self.motion_vectors
            && self
                .preview
                .as_ref()
                .is_some_and(|p| p.motion_report().is_some())
        {
            return Motion;
        }
        match self.lighting_preview {
            Some(view) => Lighting(view),
            None if self.motion_vectors => Motion,
            None => Scene,
        }
    }

    fn choose_view(&mut self, view: View) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction()
                && !self.has_gesture()
                && !self.showing_recipe_preview(),
            "Finish the current edit before changing views"
        );
        ensure!(
            view == Scene || self.viewport_ascii_source().is_none(),
            "Switch the camera display to Scene color first"
        );
        match view {
            Lighting(next) => self.set_lighting_preview(next, true)?,
            Scene | Motion => {
                if let Some(previous) = self.lighting_preview {
                    self.set_lighting_preview(previous, false)?;
                }
            }
        }
        self.set_motion_vectors(view == Motion);
        Ok(())
    }

    pub(super) fn viewport_views(&mut self, ui: &mut egui::Ui) {
        let current = self.diagnostic_view();
        let editing = self.session.has_active_transaction() || self.has_gesture();
        let button = egui::Button::new("Views").selected(current != Scene);
        let (response, _) = menu::MenuButton::from_button(button)
            .config(
                menu::MenuConfig::new()
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
            )
            .ui(ui, |ui| {
                ui.set_width(218.0);
                ui.set_max_height((ui.ctx().content_rect().height() - 96.0).max(64.0));
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if editing {
                        ui.weak("Finish the current edit to change views.");
                    }
                    ui.add_enabled_ui(!editing, |ui| self.view_choices(ui, current));
                });
            });
        response.on_hover_text("Inspect the viewport without changing the saved scene.");
        let label = if current == Motion && self.viewport_ascii_source().is_some() {
            "Motion paused"
        } else {
            current.label()
        };
        if current != Scene
            && ui
                .add_enabled(!editing, egui::Button::new(format!("{label} ×")))
                .on_hover_text(Scene.hint())
                .clicked()
            && let Err(error) = self.choose_view(Scene)
        {
            self.error = Some(format!("Viewport: {error:#}"));
        }
    }

    fn view_choices(&mut self, ui: &mut egui::Ui, current: View) {
        let ascii = self.viewport_ascii_source().is_some();
        let mut choice = None;
        let mut option = |ui: &mut egui::Ui, view: View| {
            if ui
                .selectable_label(current == view, view.label())
                .on_hover_text(view.hint())
                .clicked()
            {
                choice = Some(view);
                ui.close();
            }
        };
        option(ui, Scene);
        if self.motion_vectors && self.lighting_preview.is_some() {
            ui.weak("Motion and lighting requested. Choose a view to replace both.");
        }
        if ascii {
            ui.weak("Switch the camera display to Scene color for diagnostics.");
        } else {
            option(ui, Motion);
            if self.local_lights().is_some() {
                for (title, modes) in [
                    ("Surface", SURFACES),
                    ("Lighting and shadows", LIGHTS),
                    ("Color and effects", COLOR),
                ] {
                    ui.separator();
                    ui.weak(title);
                    for &mode in modes {
                        option(ui, Lighting(mode));
                    }
                }
            } else {
                ui.weak("Surface, lighting and color views require HDR lighting.");
            }
        }
        if let Some(view) = choice
            && let Err(error) = self.choose_view(view)
        {
            self.error = Some(format!("Viewport: {error:#}"));
        }
        if self.physics_scene() || self.can_hide_scene_ui() {
            ui.separator();
            ui.weak("Overlays");
            if self.physics_scene() {
                let mut colliders = self.collider_view;
                if ui.checkbox(&mut colliders, "Colliders").changed()
                    && let Err(error) = self.set_collider_view(colliders)
                {
                    self.error = Some(format!("Collider view: {error:#}"));
                }
            }
            if self.can_hide_scene_ui() {
                let mut visible = !self.scene_ui_hidden();
                if ui.checkbox(&mut visible, "Show UI in Scene").changed()
                    && let Err(error) = self.set_scene_ui_hidden(!visible)
                {
                    self.error = Some(format!("{error:#}"));
                }
            }
        }
    }
}
