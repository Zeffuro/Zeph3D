use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Pos2, Rect, Stroke, vec2};
use glam::{DVec3, Mat4};
use zeph_render::{CameraInterpolation, CameraMotion, EditorCamera, SceneCamera};

use crate::{
    editor::{Editor, scene_cameras::camera_name, theme},
    preview::{CAMERA_MONITOR_EXTENT, Preview},
};

const ASPECT: f32 = CAMERA_MONITOR_EXTENT.width as f32 / CAMERA_MONITOR_EXTENT.height as f32;
const MARGIN: f32 = 8.0;
const TITLE_HEIGHT: f32 = 24.0;

impl Editor {
    fn camera_overlays_available(&self) -> bool {
        !self.play.active() && !self.showing_recipe_preview() && self.runtime_ui_preview().is_none()
    }

    pub(in crate::editor) fn camera_guide_requested(&self) -> bool {
        self.camera_overlays_available()
            && !self.motion_vectors
            && self.viewport_ascii_source().is_none()
            && self.selected_placed_camera().is_some_and(|selected| {
                self.preview_scene_camera()
                    .is_none_or(|active| active.id != selected.id)
            })
    }

    pub(in crate::editor) fn monitor_camera(&self) -> Option<&SceneCamera> {
        (self.camera_monitor.enabled && self.camera_overlays_available())
            .then(|| self.selected_placed_camera())
            .flatten()
    }

    pub(super) fn prepare_camera_monitor(&mut self, ui: &egui::Ui) {
        let extent = self.preview_extent();
        let size = vec2(extent.width as f32, extent.height as f32);
        let available = ui.available_size();
        let scale = (available.x / size.x).min(available.y / size.y).max(0.0);
        let fits = bounds(Rect::from_min_size(Pos2::ZERO, size * scale)).is_some();
        let camera = self
            .monitor_camera()
            .filter(|_| fits)
            .map(|view| view.id.clone());
        self.camera_monitor.request(
            camera
                .as_deref()
                .map(|camera| (self.selected.as_str(), camera)),
        );
    }

    pub(super) fn camera_monitor_due(&self) -> bool {
        self.camera_monitor.delay(Instant::now()) == Some(Duration::ZERO)
    }

    pub(super) fn schedule_camera_monitor(&self, ui: &egui::Ui) {
        if let Some(delay) = self.camera_monitor.delay(Instant::now()) {
            ui.ctx().request_repaint_after(delay);
        }
    }

    pub(super) fn camera_monitor_toggle(&mut self, ui: &mut egui::Ui) {
        if self.camera_overlays_available() && self.selected_placed_camera().is_some() {
            ui.toggle_value(&mut self.camera_monitor.enabled, "Camera preview")
                .on_hover_text("Show the selected camera beside the editable scene");
        }
    }

    pub(super) fn show_camera_monitor(&self, ui: &egui::Ui, response: &egui::Response) -> bool {
        let mut area = None;
        if let Some((camera, rect)) = self.monitor_camera().zip(bounds(response.interact_rect)) {
            area = Some(rect);
            let painter = ui.painter().with_clip_rect(rect);
            let header =
                Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.top() + TITLE_HEIGHT));
            let image = Rect::from_min_max(Pos2::new(rect.left(), header.bottom()), rect.max);
            painter.rect_filled(rect, 5.0, ui.visuals().panel_fill);
            let title = self
                .camera_scene()
                .map_or(camera.name.as_str(), |scene| camera_name(scene, camera));
            painter.with_clip_rect(header.shrink2(vec2(7.0, 0.0))).text(
                header.left_center() + vec2(7.0, 0.0),
                Align2::LEFT_CENTER,
                title,
                egui::TextStyle::Small.resolve(ui.style()),
                ui.visuals().text_color(),
            );
            if let Some(texture) = self.camera_monitor.texture() {
                painter.image(
                    texture,
                    image,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            } else if let Some(error) = self.camera_monitor.error() {
                painter.text(
                    image.center(),
                    Align2::CENTER_CENTER,
                    "Preview unavailable",
                    egui::TextStyle::Small.resolve(ui.style()),
                    ui.visuals().error_fg_color,
                );
                ui.interact(
                    image,
                    response.id.with("camera-monitor-error"),
                    egui::Sense::hover(),
                )
                .on_hover_text(error);
            }
            painter.rect_stroke(
                rect,
                5.0,
                ui.visuals().widgets.noninteractive.bg_stroke,
                egui::StrokeKind::Inside,
            );
        }
        super::orientation::blocks_viewport(
            ui,
            response.id.with("camera-monitor"),
            area,
            self.has_gesture() || self.navigation.capturing(),
        )
    }

    pub(super) fn camera_monitor_bounds(&self, rect: Rect) -> Option<Rect> {
        self.monitor_camera()?;
        bounds(rect)
    }

    pub(super) fn draw_camera_guide(&self, ui: &egui::Ui, rect: Rect) {
        if !self.camera_guide_requested() {
            return;
        }
        let Some((scene, camera)) = self.camera_scene().zip(self.selected_placed_camera()) else {
            return;
        };
        let Some(projection) = self
            .preview
            .as_ref()
            .and_then(Preview::captured_viewport_projection)
        else {
            return;
        };
        let motion = scene.cameras.motion(&camera.id);
        let Ok(camera) = self.scrubbed_scene_camera(scene, camera) else {
            return;
        };
        let depth = self
            .editor_camera()
            .map_or(1.0, |view| (view.distance() * 0.12).clamp(0.6, 4.0));
        let (Ok(near), Ok(far)) = (
            camera.guide_corners(CAMERA_MONITOR_EXTENT, 0.1),
            camera.guide_corners(CAMERA_MONITOR_EXTENT, depth),
        ) else {
            return;
        };
        let matrix = Mat4::from_cols_array_2d(&projection.clip_from_world()).as_dmat4();
        let painter = ui.painter().with_clip_rect(rect);
        let stroke = Stroke::new(1.25, theme::accent(ui));
        let line = |from: [f32; 3], to: [f32; 3]| {
            if let Some(segment) = super::grid::screen_segment(
                rect,
                matrix,
                DVec3::from_array(from.map(f64::from)),
                DVec3::from_array(to.map(f64::from)),
            ) {
                painter.line_segment(segment, stroke);
            }
        };
        for index in 0..4 {
            let next = (index + 1) % 4;
            line(near[index], near[next]);
            line(far[index], far[next]);
            line(near[index], far[index]);
        }
        if let Some(CameraMotion::Path(path)) = motion {
            for keys in path.keys.windows(2) {
                if keys[0].interpolation != CameraInterpolation::Hold
                    && let (Ok(from), Ok(to)) = (
                        EditorCamera::from_pose(keys[0].pose),
                        EditorCamera::from_pose(keys[1].pose),
                    )
                {
                    line(from.eye(), to.eye());
                }
            }
        }
    }
}

fn bounds(scene: Rect) -> Option<Rect> {
    let width = (scene.width() * 0.32)
        .clamp(132.0, 320.0)
        .min(scene.width() - 2.0 * MARGIN)
        .min((scene.height() - 138.0 - TITLE_HEIGHT) * ASPECT);
    let height = width / ASPECT + TITLE_HEIGHT;
    (width >= 132.0 && height + 138.0 <= scene.height()).then(|| {
        Rect::from_min_size(
            scene.right_bottom() - vec2(width + MARGIN, height + MARGIN),
            vec2(width, height),
        )
    })
}
