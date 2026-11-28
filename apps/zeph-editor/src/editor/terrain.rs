use anyhow::{Result, ensure};
use eframe::egui;
use serde::Serialize;
use zeph_render::{TerrainBrush, TerrainSettings, editing::EditCommand};

use super::{Editor, lighting::Draft, scene_entities};

mod adjust;
mod brush;

pub(super) const SET_TERRAIN: &str = "set_terrain";
pub(super) const SCULPT_TERRAIN: &str = "sculpt_terrain";

#[derive(Serialize)]
pub(super) struct Tools {
    pub(super) enabled: bool,
    radius: f32,
    amount: f32,
    #[serde(skip)]
    draft: Draft<TerrainSettings>,
    #[serde(skip)]
    sample: [u16; 2],
    #[serde(skip)]
    stroke: Option<brush::Stroke>,
    #[serde(skip)]
    adjustment: Option<adjust::Adjustment>,
    #[cfg(windows)]
    #[serde(skip)]
    cursor_clip: Option<super::navigation::cursor::VisibleClip>,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            enabled: false,
            radius: 1.25,
            amount: 0.5,
            draft: Draft::default(),
            sample: [0; 2],
            stroke: None,
            adjustment: None,
            #[cfg(windows)]
            cursor_clip: None,
        }
    }
}

impl Tools {
    pub(super) fn leave_scene(&mut self) {
        self.enabled = false;
        self.reset_draft();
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

    fn brush_values(&mut self, ui: &mut egui::Ui) {
        ui.label("Radius");
        ui.add(
            egui::DragValue::new(&mut self.radius)
                .range(adjust::RADIUS)
                .speed(0.05)
                .suffix(" m"),
        );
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
        self.terrain_tools.radius = radius;
        self.terrain_tools.amount = amount;
        self.error = None;
        Ok(())
    }

    pub(super) fn add_terrain_for_sculpting(&mut self) -> Result<()> {
        self.apply_edit(EditCommand::SetTerrain {
            scene: self.selected.clone(),
            terrain: Some(TerrainSettings::default()),
        })?;
        self.set_terrain_brush(true, None, None)?;
        self.status = "Terrain added. Click or drag on it to sculpt.".into();
        Ok(())
    }

    pub(super) fn brush_controls(&mut self, ui: &mut egui::Ui) {
        let lowering = self.terrain_tools.amount.is_sign_negative();
        for (lower, label) in [(false, "Raise"), (true, "Lower")] {
            if ui.selectable_label(lower == lowering, label).clicked() {
                let amount = self.terrain_tools.amount.abs();
                let strength = if amount == 0.0 { 0.5 } else { amount };
                self.terrain_tools.amount = if lower { -strength } else { strength };
            }
        }
        self.terrain_tools.brush_values(ui);
    }

    pub(super) fn terrain_settings(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = scene_entities(&self.session, &self.selected) else {
            return;
        };
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let mut edit = None;
        egui::CollapsingHeader::new("Terrain").show(ui, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                let Some(current) = scene.terrain.as_ref() else {
                    if ui.button("Add terrain").clicked() {
                        edit = Some(Some(TerrainSettings::default()));
                    }
                    return;
                };
                let tools = &mut self.terrain_tools;
                let draft = tools
                    .draft
                    .value(&self.selected, self.session.revision(), || current.clone());
                edit_settings(ui, draft, &mut tools.sample);
                ui.horizontal_wrapped(|ui| {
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
                ui.weak("Select Sculpt terrain in the viewport to raise or lower the surface.");
                ui.horizontal_wrapped(|ui| tools.brush_values(ui));
            });
        });
        if let Some(terrain) = edit {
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
        if (width, depth) != (draft.width, draft.depth) {
            resize_samples(draft, width, depth);
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Low color");
        ui.color_edit_button_rgb(&mut draft.low_color);
        ui.label("High color");
        ui.color_edit_button_rgb(&mut draft.high_color);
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

fn resize_samples(draft: &mut TerrainSettings, width: u16, depth: u16) {
    let mut heights = vec![0.0; usize::from(width) * usize::from(depth)];
    let columns = usize::from(width.min(draft.width));
    for (row, old) in heights
        .chunks_exact_mut(usize::from(width))
        .zip(draft.heights.chunks_exact(usize::from(draft.width)))
    {
        row[..columns].copy_from_slice(&old[..columns]);
    }
    draft.width = width;
    draft.depth = depth;
    draft.heights = heights;
}
