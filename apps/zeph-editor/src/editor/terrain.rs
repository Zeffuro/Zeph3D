use anyhow::{Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use zeph_render::{TerrainBrush, TerrainSettings, editing::EditCommand};

use super::{
    Editor,
    assets::{AssetBrowser, AssetPicker},
    lighting::Draft,
    navigation::CameraCommand,
    scene_entities,
};

mod adjust;
mod brush;
mod paint;

pub(super) const SET_TERRAIN: &str = "set_terrain";
pub(super) const SCULPT_TERRAIN: &str = "sculpt_terrain";

pub(super) struct Tools {
    pub(super) enabled: bool,
    pub(super) mode: BrushMode,
    radius: f32,
    amount: f32,
    paint_layer: usize,
    opacity: f32,
    draft: Draft<TerrainSettings>,
    texture_picker: AssetPicker,
    sample: [u16; 2],
    stroke: Option<brush::Stroke>,
    adjustment: Option<adjust::Adjustment>,
    #[cfg(windows)]
    cursor_clip: Option<super::navigation::cursor::VisibleClip>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BrushMode {
    Sculpt,
    Paint,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: BrushMode::Sculpt,
            radius: 1.25,
            amount: 0.5,
            paint_layer: 0,
            opacity: 0.7,
            draft: Draft::default(),
            texture_picker: AssetPicker::default(),
            sample: [0; 2],
            stroke: None,
            adjustment: None,
            #[cfg(windows)]
            cursor_clip: None,
        }
    }
}

impl Tools {
    pub(super) fn snapshot(&self) -> Value {
        let mut state = json!({
            "enabled": self.enabled,
            "radius": self.radius,
            "amount": self.amount,
        });
        if self.enabled && self.mode == BrushMode::Paint {
            state["mode"] = json!("paint");
            state["paint_layer"] = json!(self.paint_layer);
            state["opacity"] = json!(self.opacity);
        }
        state
    }

    pub(super) fn leave_scene(&mut self) {
        self.enabled = false;
        self.mode = BrushMode::Sculpt;
        self.paint_layer = 0;
        self.reset_draft();
        self.texture_picker = AssetPicker::default();
        self.sample = [0; 2];
    }

    pub(super) fn reset_draft(&mut self) {
        self.draft = Draft::default();
    }

    pub(super) fn sculpting(&self) -> bool {
        self.stroke.is_some()
    }

    pub(super) fn capturing(&self) -> bool {
        self.sculpting() || self.adjustment.is_some()
    }

    fn strength(&self) -> f32 {
        match self.mode {
            BrushMode::Sculpt => self.amount,
            BrushMode::Paint => self.opacity,
        }
    }

    fn set_strength(&mut self, amount: f32) {
        match self.mode {
            BrushMode::Sculpt => self.amount = amount,
            BrushMode::Paint => self.opacity = amount,
        }
    }

    fn brush_values(&mut self, ui: &mut egui::Ui) {
        ui.label("Radius");
        ui.add(
            egui::DragValue::new(&mut self.radius)
                .range(adjust::RADIUS)
                .speed(0.05)
                .suffix(" m"),
        );
        if self.mode == BrushMode::Paint {
            ui.label("Opacity");
            let mut percent = self.opacity.abs() * 100.0;
            if ui
                .add(
                    egui::DragValue::new(&mut percent)
                        .range(0.0..=100.0)
                        .suffix("%"),
                )
                .changed()
            {
                self.opacity = (percent / 100.0).copysign(self.opacity);
            }
            return;
        }
        ui.label("Strength");
        let mut strength = self.amount.abs();
        if ui
            .add(
                egui::DragValue::new(&mut strength)
                    .range(adjust::STRENGTH)
                    .speed(0.05)
                    .suffix(" m"),
            )
            .changed()
        {
            self.amount = strength.copysign(self.amount);
        }
    }
}

impl Editor {
    pub(super) fn terrain(&self) -> Option<&TerrainSettings> {
        scene_entities(&self.session, &self.selected)?
            .terrain
            .as_ref()
    }

    pub(super) fn terrain_brush(&self, center: [f32; 2]) -> TerrainBrush {
        TerrainBrush {
            center,
            radius: self.terrain_tools.radius,
            amount: self.terrain_tools.amount,
        }
    }

    pub(super) fn set_terrain_brush(
        &mut self,
        enabled: bool,
        radius: Option<f32>,
        amount: Option<f32>,
    ) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction() && !self.has_gesture(),
            "Finish or cancel the current edit first"
        );
        if enabled {
            ensure!(
                self.terrain().is_some(),
                "Add terrain to the active scene first"
            );
            ensure!(
                !self.showing_recipe_preview() && self.runtime_ui_preview().is_none(),
                "Close the current viewport preview first"
            );
        }
        let radius = radius.unwrap_or(self.terrain_tools.radius);
        let amount = amount.unwrap_or(self.terrain_tools.amount);
        ensure!(
            adjust::RADIUS.contains(&radius),
            "Brush radius must be 0.125 to 16"
        );
        ensure!(
            adjust::STRENGTH.contains(&amount.abs()),
            "Brush amount must be -8 to 8"
        );
        self.terrain_tools.enabled = enabled;
        self.terrain_tools.mode = BrushMode::Sculpt;
        self.terrain_tools.radius = radius;
        self.terrain_tools.amount = amount;
        self.error = None;
        Ok(())
    }

    pub(super) fn add_terrain(&mut self, sculpt: bool) -> Result<()> {
        self.apply_edit(EditCommand::SetTerrain {
            scene: self.selected.clone(),
            terrain: Some(TerrainSettings::default()),
        })?;
        self.navigate(CameraCommand::FrameTerrain)?;
        if sculpt {
            self.set_terrain_brush(true, None, None)?;
        }
        Ok(())
    }

    pub(super) fn brush_controls(&mut self, ui: &mut egui::Ui) {
        if self.terrain_tools.mode == BrushMode::Paint {
            if self.paint_controls(ui) {
                self.brush_shortcuts(ui, "Shift+drag erases paint");
            }
            return;
        }
        let lowering = self.terrain_tools.amount.is_sign_negative();
        for (lower, label) in [(false, "Raise"), (true, "Lower")] {
            if ui.selectable_label(lower == lowering, label).clicked() {
                let amount = self.terrain_tools.amount.abs();
                let strength = if amount == 0.0 { 0.5 } else { amount };
                self.terrain_tools.amount = if lower { -strength } else { strength };
            }
        }
        self.terrain_tools.brush_values(ui);
        self.brush_shortcuts(ui, "Shift+drag lowers terrain");
    }

    fn brush_shortcuts(&self, ui: &mut egui::Ui, shifted: &str) {
        let strength = match self.terrain_tools.mode {
            BrushMode::Sculpt => "Shift+B + drag to adjust strength",
            BrushMode::Paint => "Shift+B + drag to adjust opacity",
        };
        let shortcuts = [
            (egui::Modifiers::NONE, "B + drag to adjust radius"),
            (egui::Modifiers::SHIFT, strength),
        ];
        ui.menu_button("Brush shortcuts", |ui| {
            ui.label(shifted);
            for (modifiers, hint) in shortcuts {
                if !self.keymap.uses_shortcut(egui::Key::B, modifiers) {
                    ui.label(hint);
                }
            }
            ui.label("Escape exits the brush");
        });
    }

    pub(super) fn terrain_settings(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            return;
        };
        let xy = self
            .camera_scene()
            .is_some_and(zeph_render::Scene::supports_physics_2d);
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut edit = None;
        let mut add = false;
        let mut frame = false;
        egui::CollapsingHeader::new("Terrain").show(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                let Some(current) = scene.terrain.as_ref() else {
                    if xy {
                        ui.weak("3D terrain uses the XZ plane and cannot share a scene with 2D physics.");
                    }
                    add = ui
                        .add_enabled(!xy || !scene.has_physics_2d(), egui::Button::new(if xy {
                            "Add 3D terrain"
                        } else {
                            "Add terrain"
                        }))
                        .clicked();
                    return;
                };
                let tools = &mut self.terrain_tools;
                let draft = tools
                    .draft
                    .value(&self.selected, self.session.revision(), || current.clone());
                edit_settings(ui, draft, &mut tools.sample);
                paint::layer_settings(
                    ui,
                    draft,
                    &self.assets,
                    &mut tools.texture_picker,
                    !self.extensions.current().hide_asset_thumbnails,
                );
                ui.horizontal_wrapped(|ui| {
                    frame = ui.button("Frame terrain").clicked();
                    let changed = draft != current;
                    if ui
                        .add_enabled(changed, egui::Button::new("Apply terrain"))
                        .clicked()
                    {
                        edit = Some(Some(draft.clone()));
                    }
                    if ui
                        .add_enabled(changed, egui::Button::new("Revert changes"))
                        .clicked()
                    {
                        draft.clone_from(current);
                    }
                    if ui.button("Remove terrain").clicked() {
                        edit = Some(None);
                    }
                });
                ui.separator();
                ui.weak("Use the viewport to sculpt heights or paint a surface layer.");
                ui.horizontal_wrapped(|ui| tools.brush_values(ui));
            });
        });
        if add {
            if let Err(error) = self.add_terrain(false) {
                self.error = Some(format!("Add terrain: {error:#}"));
            }
        } else if frame {
            if let Err(error) = self.navigate(CameraCommand::FrameTerrain) {
                self.error = Some(format!("Frame terrain: {error:#}"));
            }
        } else if let Some(terrain) = edit {
            self.execute(EditCommand::SetTerrain {
                scene: self.selected.clone(),
                terrain,
            });
        }
    }
}

fn edit_settings(ui: &mut egui::Ui, draft: &mut TerrainSettings, sample: &mut [u16; 2]) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Origin");
        for (axis, coordinate) in ["X", "Y", "Z"].into_iter().zip(&mut draft.origin) {
            super::theme::axis_drag(
                ui,
                axis,
                egui::DragValue::new(coordinate)
                    .range(-10_000.0..=10_000.0)
                    .speed(0.1),
            );
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Cell size");
        ui.add(
            egui::DragValue::new(&mut draft.cell_size)
                .range(0.125..=8.0)
                .speed(0.05),
        );
        ui.label("Samples");
        let (mut width, mut depth) = (draft.width, draft.depth);
        super::theme::axis_drag(ui, "X", egui::DragValue::new(&mut width).range(2..=25));
        super::theme::axis_drag(ui, "Z", egui::DragValue::new(&mut depth).range(2..=25));
        if (width, depth) != (draft.width, draft.depth)
            && let Err(error) = draft.resize_samples(width, depth)
        {
            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Low color");
        color_setting(ui, &mut draft.low_color);
        ui.label("High color");
        color_setting(ui, &mut draft.high_color);
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Sample");
        sample[0] = sample[0].min(draft.width - 1);
        sample[1] = sample[1].min(draft.depth - 1);
        super::theme::axis_drag(
            ui,
            "X",
            egui::DragValue::new(&mut sample[0]).range(0..=draft.width - 1),
        );
        super::theme::axis_drag(
            ui,
            "Z",
            egui::DragValue::new(&mut sample[1]).range(0..=draft.depth - 1),
        );
        let index = usize::from(sample[1]) * usize::from(draft.width) + usize::from(sample[0]);
        ui.label("Height offset");
        ui.add(
            egui::DragValue::new(&mut draft.heights[index])
                .range(-16.0..=16.0)
                .speed(0.05),
        );
    });
    let end_x = draft.origin[0] + f32::from(draft.width - 1) * draft.cell_size;
    let end_z = draft.origin[2] + f32::from(draft.depth - 1) * draft.cell_size;
    ui.label(format!(
        "Bounds X {:.2} to {end_x:.2}   Z {:.2} to {end_z:.2}",
        draft.origin[0], draft.origin[2]
    ));
}

fn color_setting(ui: &mut egui::Ui, color: &mut [f32; 3]) {
    let mut edited = *color;
    if ui.color_edit_button_rgb(&mut edited).changed() {
        *color = edited;
    }
}
