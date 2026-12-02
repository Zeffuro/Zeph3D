use std::f32::consts::TAU;

use anyhow::{Context, Result};
use eframe::egui::{self, Color32, CursorIcon, Event, Key, PointerButton, Pos2, Rect};
use glam::Vec2;
use zeph_render::{
    EditorCamera, TerrainBrush, TerrainSettings, ViewportProjection, editing::EditCommand,
};

use super::super::{
    Editor, PreviewRestart,
    viewport::{render_pixel, viewport_input_available},
};
use super::BrushMode;
use super::adjust::{Adjustment, Kind as AdjustKind};

#[cfg(test)]
mod tests;

pub(super) struct Stroke {
    terrain: TerrainSettings,
    brush: TerrainBrush,
    layer: Option<usize>,
    rect: Rect,
    camera: Option<EditorCamera>,
    pointer: Option<Pos2>,
    last: Option<Vec2>,
    distance_to_stamp: f32,
}

impl Stroke {
    fn new(
        terrain: TerrainSettings,
        brush: TerrainBrush,
        layer: Option<usize>,
        rect: Rect,
        camera: Option<EditorCamera>,
    ) -> Self {
        Self {
            terrain,
            brush,
            layer,
            rect,
            camera,
            pointer: None,
            last: None,
            distance_to_stamp: 0.0,
        }
    }

    fn sample(&mut self, pointer: Pos2, hit: Option<[f32; 3]>) -> Result<()> {
        if self.pointer.replace(pointer) == Some(pointer) {
            return Ok(());
        }
        let Some([x, _, z]) = hit else {
            self.last = None;
            return Ok(());
        };
        let point = Vec2::new(x, z);
        let spacing = self.brush.radius * 0.5;
        if let Some(previous) = self.last.replace(point) {
            let distance = previous.distance(point);
            if distance == 0.0 {
                return Ok(());
            }
            while self.distance_to_stamp <= distance {
                self.brush.center = previous
                    .lerp(point, self.distance_to_stamp / distance)
                    .to_array();
                self.stamp()?;
                self.distance_to_stamp += spacing;
            }
            self.distance_to_stamp -= distance;
        } else {
            self.brush.center = point.to_array();
            self.stamp()?;
            self.distance_to_stamp = spacing;
        }
        Ok(())
    }

    fn stamp(&mut self) -> Result<()> {
        match self.layer {
            Some(layer) => self.terrain.paint(layer, self.brush),
            None => self.terrain.sculpt(self.brush),
        }
    }
}

#[derive(Clone, Copy)]
enum PointerSample {
    Press {
        pos: Pos2,
        modifiers: egui::Modifiers,
        brush_key: bool,
    },
    Move(Pos2),
    Release(Pos2),
    Lost,
}

#[derive(Default)]
struct BrushInput {
    hits: Vec<(Pos2, Option<[f32; 3]>)>,
    released: bool,
    lower: bool,
}

fn pointer_samples(ui: &egui::Ui) -> Vec<PointerSample> {
    ui.input(|input| {
        let mut brush_key = input
            .events
            .iter()
            .find_map(|event| match event {
                Event::Key {
                    key: Key::B,
                    pressed,
                    repeat: false,
                    ..
                } => Some(!pressed),
                _ => None,
            })
            .unwrap_or_else(|| input.key_down(Key::B));
        input
            .events
            .iter()
            .filter_map(|event| match *event {
                Event::Key {
                    key: Key::B,
                    pressed,
                    ..
                } => {
                    brush_key = pressed;
                    None
                }
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers,
                } if !modifiers.alt => Some(PointerSample::Press {
                    pos,
                    modifiers,
                    brush_key,
                }),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } => Some(PointerSample::Release(pos)),
                Event::PointerMoved(pos) => Some(PointerSample::Move(pos)),
                Event::PointerGone => Some(PointerSample::Lost),
                _ => None,
            })
            .collect()
    })
}

impl Editor {
    pub(in crate::editor) fn terrain_stroke_camera(&self) -> Option<EditorCamera> {
        self.terrain_tools.stroke.as_ref()?.camera
    }

    pub(in crate::editor) fn interact_terrain_brush(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
    ) -> Result<()> {
        self.update_terrain_brush(ui, response, |editor, point| {
            editor
                .preview
                .as_ref()?
                .terrain_hit(render_pixel(response.rect, point)?)
        })?;
        let adjustment = self.terrain_tools.adjustment;
        if let Some(adjustment) = adjustment {
            draw_brush_badge(ui, response.rect, &adjustment.label(&self.terrain_tools));
        }
        let point = adjustment.map(|adjustment| adjustment.anchor).or_else(|| {
            response.hover_pos().or_else(|| {
                self.terrain_tools
                    .sculpting()
                    .then(|| response.interact_pointer_pos())
                    .flatten()
            })
        });
        if let Some(point) = point {
            let hit = self
                .preview
                .as_ref()
                .and_then(|preview| preview.terrain_hit(render_pixel(response.rect, point)?));
            let projection = self
                .preview
                .as_ref()
                .and_then(crate::preview::Preview::authored_pick_frame)
                .map(|frame| frame.view());
            self.draw_terrain_brush(ui, response.rect, point, hit, projection);
        }
        Ok(())
    }

    fn update_terrain_brush(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        hit_at: impl Fn(&Editor, Pos2) -> Option<[f32; 3]>,
    ) -> Result<()> {
        #[cfg(windows)]
        let was_capturing = self.terrain_tools.capturing();
        let samples = pointer_samples(ui);
        if self.terrain_tools.sculpting() || !self.adjust_brush(ui, response, &samples) {
            let input =
                self.terrain_brush_samples(ui, response, &samples, |point| hit_at(self, point));
            self.update_terrain_stroke(response.rect, input)?;
        }
        #[cfg(windows)]
        {
            if !self.terrain_tools.capturing() {
                self.terrain_tools.cursor_clip = None;
            } else if !was_capturing {
                self.terrain_tools.cursor_clip = self.confine_edit_cursor(ui, response);
            }
            if let Some(clip) = &mut self.terrain_tools.cursor_clip {
                clip.refresh(ui.ctx());
            }
        }
        Ok(())
    }

    fn adjust_brush(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        samples: &[PointerSample],
    ) -> bool {
        for &sample in samples {
            if let Some(adjustment) = self.terrain_tools.adjustment {
                match sample {
                    PointerSample::Move(pos) => {
                        adjustment.update(pos.x, &mut self.terrain_tools);
                        ui.ctx().request_repaint();
                    }
                    PointerSample::Release(pos) => {
                        adjustment.update(pos.x, &mut self.terrain_tools);
                        self.terrain_tools.adjustment = None;
                        ui.ctx().request_repaint();
                        return true;
                    }
                    PointerSample::Lost => {
                        self.cancel_terrain_stroke();
                        ui.ctx().request_repaint();
                        return true;
                    }
                    PointerSample::Press { .. } => {}
                }
            } else if let PointerSample::Press {
                pos,
                modifiers,
                brush_key: true,
            } = sample
                && !modifiers.ctrl
                && !modifiers.command
                && !ui.ctx().text_edit_focused()
                && brush_press_in_viewport(ui, response, pos)
                && !self.keymap.uses_shortcut(Key::B, modifiers)
            {
                let kind = if modifiers.shift {
                    AdjustKind::Strength
                } else {
                    AdjustKind::Radius
                };
                response.request_focus();
                self.terrain_tools.adjustment = Some(Adjustment::new(
                    kind,
                    pos,
                    response.rect,
                    &self.terrain_tools,
                ));
            } else if let PointerSample::Press { pos, .. } = sample
                && brush_press_in_viewport(ui, response, pos)
            {
                // The first viewport press owns the gesture.
                return false;
            }
        }
        if self.terrain_tools.adjustment.is_none() {
            return false;
        }
        if !ui.input(|input| input.pointer.primary_down()) {
            self.cancel_terrain_stroke();
        }
        true
    }

    fn terrain_brush_samples(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        samples: &[PointerSample],
        hit_at: impl Fn(Pos2) -> Option<[f32; 3]>,
    ) -> Option<BrushInput> {
        let mut active = self.terrain_tools.sculpting();
        let mut input = BrushInput::default();
        for &sample in samples {
            match sample {
                PointerSample::Press {
                    pos,
                    modifiers,
                    brush_key: false,
                } if !active && brush_press_in_viewport(ui, response, pos) => {
                    if let Some(hit) = hit_at(pos) {
                        response.request_focus();
                        input.hits.push((pos, Some(hit)));
                        input.lower = modifiers.shift;
                        active = true;
                    }
                }
                PointerSample::Move(pos) if active => input.hits.push((pos, hit_at(pos))),
                PointerSample::Release(pos) if active => {
                    input.hits.push((pos, hit_at(pos)));
                    input.released = true;
                    return Some(input);
                }
                PointerSample::Lost if active => return None,
                _ => {}
            }
        }
        (!active || ui.input(|input| input.pointer.primary_down())).then_some(input)
    }

    pub(in crate::editor) fn terrain_brush_available(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
    ) -> bool {
        let escape = ui.input(|input| input.key_pressed(Key::Escape));
        let has_terrain = self.terrain().is_some();
        if escape || !has_terrain {
            self.terrain_tools.enabled = false;
        }
        let available = self.terrain_tools.enabled
            && response.enabled()
            && !ui.ctx().any_popup_open()
            && ui
                .ctx()
                .memory(|memory| memory.allows_interaction(response.layer_id))
            && ui.input(viewport_input_available)
            && self
                .terrain_tools
                .stroke
                .as_ref()
                .is_none_or(|stroke| stroke.rect == response.rect)
            && self
                .terrain_tools
                .adjustment
                .is_none_or(|adjustment| adjustment.rect == response.rect);
        if !available {
            self.cancel_terrain_stroke();
        }
        available
    }

    fn update_terrain_stroke(&mut self, rect: Rect, input: Option<BrushInput>) -> Result<()> {
        let Some(input) = input else {
            self.cancel_terrain_stroke();
            return Ok(());
        };
        if input.hits.is_empty() {
            return Ok(());
        }
        if self.terrain_tools.stroke.is_none() {
            let Some((_, Some([x, _, z]))) = input.hits.first().copied() else {
                return Ok(());
            };
            let terrain = self.terrain().context("No terrain to edit")?.clone();
            let layer = if self.terrain_tools.mode == BrushMode::Paint {
                let Some(layer) = self.terrain_tools.selected_layer(&terrain) else {
                    return Ok(());
                };
                Some(layer)
            } else {
                None
            };
            let mut brush = self.terrain_brush([x, z]);
            brush.amount = self.terrain_tools.strength();
            if input.lower {
                brush.amount = -brush.amount.abs();
            }
            self.session.begin_transaction()?;
            self.terrain_tools.stroke = Some(Stroke::new(
                terrain,
                brush,
                layer,
                rect,
                self.editor_camera(),
            ));
        }
        let stroke = self.terrain_tools.stroke.as_mut().expect("terrain stroke");
        for (pointer, hit) in input.hits {
            stroke.sample(pointer, hit)?;
        }
        let painted = stroke.layer.is_some();
        let terrain = stroke.terrain.clone();
        if self.terrain() != Some(&terrain) {
            self.session.preview_transaction([EditCommand::SetTerrain {
                scene: self.selected.clone(),
                terrain: Some(terrain),
            }])?;
            self.invalidate_terrain_preview();
        }
        if input.released {
            let changed = self.session.commit_transaction()?;
            self.terrain_tools.stroke = None;
            if changed {
                self.preview_pending = true;
                self.clear_recipe_preview();
                self.recipe_packages.clear_preview();
                self.terrain_tools.reset_draft();
                self.status = if painted {
                    "Terrain painted"
                } else {
                    "Terrain sculpted"
                }
                .into();
                self.error = None;
            } else {
                self.status = if painted {
                    "No terrain paint changed. Check the layer, radius and opacity."
                } else {
                    "No terrain heights changed. Check brush radius and strength."
                }
                .into();
            }
        }
        Ok(())
    }

    pub(in crate::editor) fn cancel_terrain_stroke(&mut self) {
        #[cfg(windows)]
        {
            self.terrain_tools.cursor_clip = None;
        }
        if let Some(adjustment) = self.terrain_tools.adjustment.take() {
            adjustment.restore(&mut self.terrain_tools);
        }
        if self.terrain_tools.stroke.take().is_none() {
            return;
        }
        match self.session.cancel_transaction() {
            Ok(()) => {
                self.invalidate_terrain_preview();
                self.status = "Terrain stroke canceled".into();
            }
            Err(error) => self.error = Some(format!("Terrain: {error:#}")),
        }
    }

    fn invalidate_terrain_preview(&mut self) {
        self.restart_preview
            .get_or_insert(PreviewRestart::PreserveTick);
        self.preview_pending = true;
    }

    fn draw_terrain_brush(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        pointer: Pos2,
        hit: Option<[f32; 3]>,
        projection: Option<ViewportProjection>,
    ) {
        if !rect.contains(pointer) {
            return;
        }
        let painter = ui.painter().with_clip_rect(rect);
        let Some([x, y, z]) = hit else {
            if self.terrain_tools.adjustment.is_none() {
                ui.ctx().set_cursor_icon(CursorIcon::NotAllowed);
                draw_brush_badge(ui, rect, "Aim at the terrain");
            }
            return;
        };
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        let lowering = self.terrain_tools.stroke.as_ref().map_or_else(
            || {
                self.terrain_tools.amount.is_sign_negative()
                    || ui.input(|input| input.modifiers.shift && !input.key_down(Key::B))
            },
            |stroke| stroke.brush.amount.is_sign_negative(),
        );
        let color = if lowering {
            Color32::from_rgb(255, 190, 107)
        } else {
            Color32::from_rgb(99, 231, 189)
        };
        let radius = self.terrain_tools.radius;
        if let (Some(projection), Some(terrain)) = (projection, self.terrain()) {
            let extent = projection.extent();
            let outline = (0..=48).map(|step| {
                let (sin, cos) = (TAU * step as f32 / 48.0).sin_cos();
                let x = x + radius * cos;
                let z = z + radius * sin;
                let height = terrain.surface_height([x, z]).unwrap_or(y);
                let [px, py] = projection.project([x, height, z])?;
                Some(egui::pos2(
                    rect.left() + px as f32 / extent.width as f32 * rect.width(),
                    rect.top() + py as f32 / extent.height as f32 * rect.height(),
                ))
            });
            let mut previous = None;
            for point in outline {
                if let (Some(from), Some(to)) = (previous, point) {
                    painter.line_segment([from, to], egui::Stroke::new(3.0, Color32::BLACK));
                    painter.line_segment([from, to], egui::Stroke::new(1.5, color));
                }
                previous = point;
            }
        }
        painter.circle_stroke(pointer, 5.0, egui::Stroke::new(3.0, Color32::BLACK));
        painter.circle_stroke(pointer, 5.0, egui::Stroke::new(1.5, color));
    }
}

fn brush_press_in_viewport(ui: &egui::Ui, response: &egui::Response, pos: Pos2) -> bool {
    response.interact_rect.contains(pos) && ui.ctx().layer_id_at(pos) == Some(response.layer_id)
}

fn draw_brush_badge(ui: &egui::Ui, rect: Rect, label: &str) {
    let painter = ui.painter().with_clip_rect(rect);
    let galley = painter.layout_no_wrap(
        label.into(),
        egui::TextStyle::Small.resolve(ui.style()),
        ui.visuals().text_color(),
    );
    let badge = Rect::from_min_size(
        rect.left_bottom() + egui::vec2(8.0, -galley.size().y - 12.0),
        galley.size() + egui::vec2(12.0, 6.0),
    );
    painter.rect_filled(badge, 4.0, ui.visuals().extreme_bg_color);
    painter.galley(
        badge.min + egui::vec2(6.0, 3.0),
        galley,
        ui.visuals().text_color(),
    );
}
