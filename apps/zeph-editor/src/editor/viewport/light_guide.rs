use std::f64::consts::TAU;

use eframe::egui::{self, Rect, Stroke};
use glam::{DVec3, Mat4};

use super::{Editor, Preview, scene_entities};
use crate::editor::theme;

const SIDES: usize = 24;

impl Editor {
    pub(in crate::editor) fn entity_guide_requested(&self) -> bool {
        self.camera_guide_requested()
            || self.light_guide_selection().is_some()
            || self.character_guide_selection().is_some()
            || self.selected_collider_2d().is_some()
            || self.selected_pointer_area().is_some()
            || self.selected_bone_trigger().is_some()
    }

    fn light_guide_selection(&self) -> Option<&str> {
        if self.play.active()
            || self.showing_recipe_preview()
            || self.runtime_ui_preview().is_some()
            || self.motion_vectors
            || self.viewport_ascii_source().is_some()
        {
            return None;
        }
        let selected = self.entities.selected()?;
        if self.entities.is_hidden(selected) {
            return None;
        }
        self.local_lights()?
            .iter()
            .any(|light| light.attached_to.as_deref() == Some(selected))
            .then_some(selected)
    }

    pub(super) fn draw_light_guide(&self, ui: &egui::Ui, rect: Rect) {
        let Some(selected) = self.light_guide_selection() else {
            return;
        };
        let Some(projection) = self
            .preview
            .as_ref()
            .and_then(Preview::captured_viewport_projection)
        else {
            return;
        };
        let Some(entities) = scene_entities(&self.session, &self.selected) else {
            return;
        };
        let Ok(Some(transforms)) = entities.world_transforms(selected) else {
            return;
        };
        let clip = Mat4::from_cols_array_2d(&projection.clip_from_world()).as_dmat4();
        let painter = ui.painter().with_clip_rect(rect);
        let color = theme::accent(ui);
        for light in self
            .local_lights()
            .into_iter()
            .flatten()
            .filter(|light| light.attached_to.as_deref() == Some(selected))
        {
            let Some((origin, axis)) = light.attached_world_pose(transforms.world) else {
                continue;
            };
            let origin = origin.as_dvec3();
            let range = f64::from(light.range);
            let stroke = Stroke::new(
                1.0,
                if light.enabled {
                    color
                } else {
                    color.gamma_multiply(0.5)
                },
            );
            let mut draw = |a, b| {
                if let Some(segment) = super::grid::screen_segment(rect, clip, a, b) {
                    painter.line_segment(segment, stroke);
                }
            };
            if let Some((spot, axis)) = light.spot.as_ref().zip(axis) {
                let axis = axis.as_dvec3().normalize();
                let (u, v) = axis.any_orthonormal_pair();
                for angle in [spot.outer_degrees, spot.inner_degrees] {
                    let (sin, cos) = f64::from(angle).to_radians().sin_cos();
                    let center = origin + axis * (range * cos);
                    let radius = range * sin;
                    ring(center, u, v, radius, &mut draw);
                }
                let (sin, cos) = f64::from(spot.outer_degrees).to_radians().sin_cos();
                for outward in [u, v, -u, -v] {
                    draw(origin, origin + (axis * cos + outward * sin) * range);
                }
            } else {
                for (u, v) in [
                    (DVec3::X, DVec3::Y),
                    (DVec3::Y, DVec3::Z),
                    (DVec3::Z, DVec3::X),
                ] {
                    ring(origin, u, v, range, &mut draw);
                }
            }
        }
    }
}

fn ring(center: DVec3, u: DVec3, v: DVec3, radius: f64, mut draw: impl FnMut(DVec3, DVec3)) {
    let start = center + u * radius;
    let mut previous = start;
    for step in 1..SIDES {
        let (sin, cos) = (TAU * step as f64 / SIDES as f64).sin_cos();
        let point = center + (u * cos + v * sin) * radius;
        draw(previous, point);
        previous = point;
    }
    draw(previous, start);
}
