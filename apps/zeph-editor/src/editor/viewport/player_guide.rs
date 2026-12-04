use std::f64::consts::{PI, TAU};

use eframe::egui::{self, Rect, Stroke};
use glam::{DVec3, Mat4, Vec3};
use zeph_render::components::{MotorShape3d, PointerArea};

use super::{Editor, Preview, scene_entities};
use crate::editor::theme;

impl Editor {
    pub(super) fn character_guide_selection(&self) -> Option<(Vec3, f32, f32, MotorShape3d)> {
        if self.play.active()
            || self.showing_recipe_preview()
            || self.runtime_ui_preview().is_some()
            || self.motion_vectors
            || self.viewport_ascii_source().is_some()
        {
            return None;
        }
        let scene = scene_entities(&self.session, &self.selected)?;
        if self.entities.selection_count() == 1
            && let Some(id) = self.entities.selected()
            && !self.entities.is_hidden(id)
            && let Some(motor) = scene
                .entities
                .iter()
                .find(|entity| entity.id == id)
                .and_then(|entity| entity.components.character_motor_3d())
        {
            let (origin, _) = scene.world_rigid_transform(id).ok().flatten()?;
            return Some((
                origin + Vec3::Y * motor.feet_offset,
                motor.motor.radius,
                motor.motor.height,
                motor.motor.shape,
            ));
        }
        if !self.inspecting_player() {
            return None;
        }
        let player = scene.character.as_ref()?;
        if self.entities.is_hidden(&player.actor) {
            return None;
        }
        let actor = scene
            .entities
            .iter()
            .find(|entity| entity.id == player.actor)?;
        Some((
            player.authored_feet(actor),
            player.motor.radius,
            player.motor.height,
            player.motor.shape,
        ))
    }

    pub(super) fn draw_character_guide(&self, ui: &egui::Ui, rect: Rect) {
        let Some((feet, radius, height, shape)) = self.character_guide_selection() else {
            return;
        };
        let Some(projection) = self
            .preview
            .as_ref()
            .and_then(Preview::captured_viewport_projection)
        else {
            return;
        };
        if let MotorShape3d::Box { width, depth } = shape {
            let half_size = Vec3::new(width, height, depth) * 0.5;
            super::pointer_area::draw_area(
                ui,
                rect,
                projection,
                Mat4::from_translation(feet + Vec3::Y * half_size.y),
                PointerArea::Box { half_size },
                theme::accent(ui),
            );
            return;
        }
        let (feet, radius, height) = (feet.as_dvec3(), f64::from(radius), f64::from(height));
        let matrix = Mat4::from_cols_array_2d(&projection.clip_from_world()).as_dmat4();
        let painter = ui.painter().with_clip_rect(rect);
        let stroke = Stroke::new(1.25, theme::accent(ui));
        let line = |from, to| {
            if let Some(segment) = super::grid::screen_segment(rect, matrix, from, to) {
                painter.line_segment(segment, stroke);
            }
        };
        let bottom = feet + DVec3::Y * radius;
        let top = feet + DVec3::Y * (height - radius);
        for (center, sign) in [(bottom, -1.0), (top, 1.0)] {
            let ring = |angle: f64| center + radius * DVec3::new(angle.cos(), 0.0, angle.sin());
            for step in 0..24 {
                line(
                    ring(f64::from(step) * TAU / 24.0),
                    ring(f64::from(step + 1) * TAU / 24.0),
                );
            }
            for axis in [DVec3::X, DVec3::Z] {
                let arc = |angle: f64| {
                    center + radius * (axis * angle.cos() + DVec3::Y * (sign * angle.sin()))
                };
                for step in 0..12 {
                    line(
                        arc(f64::from(step) * PI / 12.0),
                        arc(f64::from(step + 1) * PI / 12.0),
                    );
                }
            }
        }
        for axis in [DVec3::X, -DVec3::X, DVec3::Z, -DVec3::Z] {
            line(bottom + axis * radius, top + axis * radius);
        }
    }
}
