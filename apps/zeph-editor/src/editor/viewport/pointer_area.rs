use eframe::egui::{self, Rect, Stroke};
use glam::{Mat4, Vec2, Vec3};
use zeph_render::components::PointerArea;

use super::{Editor, Preview, scene_entities};
use crate::editor::theme;

impl Editor {
    fn selected_joint_offsets(&self) -> impl Iterator<Item = &str> {
        let renderer = self.preview.as_ref().and_then(Preview::scene_renderer);
        self.entities
            .selected_ids()
            .filter(move |id| renderer.is_some_and(|renderer| renderer.has_bone_trigger(id)))
    }

    pub(super) fn selection_uses_bone_trigger(&self) -> bool {
        self.selected_joint_offsets().next().is_some()
    }

    pub(super) fn bone_trigger_selection_sampled(&self) -> bool {
        self.selected_joint_offsets().all(|id| {
            self.preview
                .as_ref()
                .and_then(Preview::scene_renderer)
                .and_then(|renderer| renderer.bone_trigger_transform(id))
                .is_some()
        })
    }

    pub(super) fn selected_pointer_area(&self) -> Option<(&str, PointerArea)> {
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
        Some((selected, entity.components.pointer_area()?))
    }

    pub(super) fn draw_pointer_area(&self, ui: &egui::Ui, rect: Rect) {
        let Some((selected, area)) = self.selected_pointer_area() else {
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
        draw_area(
            ui,
            rect,
            projection,
            transforms.world,
            area,
            theme::accent(ui),
        );
    }

    pub(super) fn selected_bone_trigger(&self) -> Option<&str> {
        if self.showing_recipe_preview()
            || self.runtime_ui_preview().is_some()
            || self.motion_vectors
            || self.viewport_ascii_source().is_some()
        {
            return None;
        }
        if self.inspecting_spawned_entity() {
            return None;
        }
        let selected = self.inspected_hierarchy().selected()?;
        if self
            .bone_guide_renderer()
            .is_some_and(|renderer| renderer.has_bone_trigger(selected))
        {
            return Some(selected);
        }
        if self.play.active() || self.restart_preview.is_none() {
            return None;
        }
        let scene = scene_entities(&self.session, &self.selected)?;
        scene
            .entities
            .iter()
            .find(|entity| entity.id == selected)?
            .components
            .bone_trigger_3d()?
            .joint
            .as_ref()?;
        Some(selected)
    }

    fn bone_guide_renderer(&self) -> Option<&zeph_render::SceneRenderer> {
        self.play
            .session
            .as_ref()
            .map(|session| &session.renderer)
            .or_else(|| self.preview.as_ref()?.scene_renderer())
    }

    pub(super) fn draw_bone_trigger(&self, ui: &egui::Ui, rect: Rect) {
        if let Some(selected) = self.selected_bone_trigger()
            && let Some(renderer) = self.bone_guide_renderer()
            && let Some(projection) = renderer.captured_viewport_projection()
            && let Some(transform) = renderer.bone_trigger_debug_transform(selected)
        {
            let accent = theme::accent(ui);
            let color = if renderer.bone_trigger_debug_active(selected) == Some(false) {
                accent.gamma_multiply(0.55)
            } else {
                accent
            };
            draw_area(
                ui,
                rect,
                projection,
                transform,
                PointerArea::Box {
                    half_size: Vec3::ONE,
                },
                color,
            );
        }
    }
}

pub(super) fn draw_area(
    ui: &egui::Ui,
    rect: Rect,
    projection: zeph_render::ViewportProjection,
    model: Mat4,
    area: PointerArea,
    color: egui::Color32,
) {
    let clip = Mat4::from_cols_array_2d(&projection.clip_from_world()).as_dmat4();
    let painter = ui.painter().with_clip_rect(rect);
    let stroke = Stroke::new(1.5, color);
    let mut line = |from, to| {
        let world = |point| model.transform_point3(point).as_dvec3();
        if let Some(segment) = super::grid::screen_segment(rect, clip, world(from), world(to)) {
            painter.line_segment(segment, stroke);
        }
    };
    match area {
        PointerArea::Rectangle { half_size } => {
            outline(rectangle(half_size, 0.0), &mut line);
        }
        PointerArea::Box { half_size } => {
            let front = rectangle(half_size.truncate(), half_size.z);
            let back = rectangle(half_size.truncate(), -half_size.z);
            outline(front, &mut line);
            outline(back, &mut line);
            for (from, to) in front.into_iter().zip(back) {
                line(from, to);
            }
        }
    }
}

fn rectangle(half_size: Vec2, z: f32) -> [Vec3; 4] {
    let Vec2 { x, y } = half_size;
    [
        Vec3::new(-x, -y, z),
        Vec3::new(x, -y, z),
        Vec3::new(x, y, z),
        Vec3::new(-x, y, z),
    ]
}

fn outline(corners: [Vec3; 4], line: &mut impl FnMut(Vec3, Vec3)) {
    for (from, to) in corners.into_iter().zip(corners.into_iter().cycle().skip(1)) {
        line(from, to);
    }
}
