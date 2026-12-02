use std::f32::consts::TAU;

use eframe::egui::{self, Rect, Stroke};
use glam::{Mat4, Vec2};
use zeph_render::components::{Collider2d, ColliderShape2d};

use super::{Editor, Preview, scene_entities};
use crate::editor::theme;

impl Editor {
    pub(super) fn selected_collider_2d(&self) -> Option<(&str, Collider2d)> {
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
        let scene = scene_entities(&self.session, &self.selected)?;
        let entity = scene.entities.iter().find(|entity| entity.id == selected)?;
        Some((selected, entity.components.collider_2d()?))
    }

    pub(super) fn draw_collider_2d(&self, ui: &egui::Ui, rect: Rect) {
        let Some((selected, collider)) = self.selected_collider_2d() else {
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
        let color = if collider.sensor {
            ui.visuals().warn_fg_color
        } else {
            theme::accent(ui)
        };
        let stroke = Stroke::new(1.5, color);
        let project = |p: Vec2| {
            transforms
                .world
                .transform_point3((p + collider.offset).extend(0.0))
                .as_dvec3()
        };
        let line = |from, to| {
            if let Some(segment) =
                super::grid::screen_segment(rect, clip, project(from), project(to))
            {
                painter.line_segment(segment, stroke);
            }
        };
        match collider.shape {
            ColliderShape2d::Box { width, height } => {
                let (x, y) = (width * 0.5, height * 0.5);
                let corners = [
                    Vec2::new(-x, -y),
                    Vec2::new(x, -y),
                    Vec2::new(x, y),
                    Vec2::new(-x, y),
                ];
                for (i, from) in corners.into_iter().enumerate() {
                    line(from, corners[(i + 1) % corners.len()]);
                }
            }
            ColliderShape2d::Circle { radius } => {
                const SIDES: u16 = 32;
                let point =
                    |i: u16| Vec2::from_angle(f32::from(i) / f32::from(SIDES) * TAU) * radius;
                for i in 0..SIDES {
                    line(point(i), point(i + 1));
                }
            }
        }
    }
}
