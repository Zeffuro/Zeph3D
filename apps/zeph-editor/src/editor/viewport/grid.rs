use eframe::egui::{self, Color32, Pos2, Rect, Stroke};
use glam::{DMat4, DVec2, DVec3, DVec4, Mat4};
use zeph_render::{EditorAxisView, EditorCamera, ViewportProjection};

use super::super::Editor;

const HALF_LINES: i64 = 24;
const X: Color32 = Color32::from_rgba_premultiplied(133, 60, 53, 146);
const Y: Color32 = Color32::from_rgba_premultiplied(71, 133, 85, 146);
const Z: Color32 = Color32::from_rgba_premultiplied(66, 104, 141, 146);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Plane {
    Xy,
    Xz,
    Yz,
}

impl Plane {
    fn for_camera(camera: EditorCamera) -> Self {
        match camera.axis_view() {
            Some(EditorAxisView::Front | EditorAxisView::Back) => Self::Xy,
            Some(EditorAxisView::Left | EditorAxisView::Right) => Self::Yz,
            Some(EditorAxisView::Top | EditorAxisView::Bottom) => Self::Xz,
            None if camera.pitch().abs() < 0.05 => {
                let (x, z) = camera.yaw().sin_cos();
                if x.abs() > z.abs() {
                    Self::Yz
                } else {
                    Self::Xy
                }
            }
            None => Self::Xz,
        }
    }

    fn axes(self) -> [(DVec3, Color32); 2] {
        match self {
            Self::Xy => [(DVec3::X, X), (DVec3::Y, Y)],
            Self::Xz => [(DVec3::X, X), (DVec3::Z, Z)],
            Self::Yz => [(DVec3::Y, Y), (DVec3::Z, Z)],
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Xy => "xy",
            Self::Xz => "xz",
            Self::Yz => "yz",
        }
    }
}

impl Editor {
    pub(in super::super) fn construction_grid_requested(&self) -> bool {
        self.extensions.current().construction_grid
            && !self.play.active()
            && self.viewport_ascii_source().is_none()
            && !self.motion_vectors
            && self.runtime_ui_preview().is_none()
    }

    pub(in super::super) fn construction_grid_plane(&self) -> Option<&'static str> {
        if self.construction_grid_requested() {
            Some(Plane::for_camera(self.editor_camera()?).name())
        } else {
            None
        }
    }

    pub(super) fn draw_construction_grid(&self, ui: &egui::Ui, rect: Rect) {
        if !self.construction_grid_requested() || !ui.is_rect_visible(rect) {
            return;
        }
        let Some((view, camera)) = self
            .preview
            .as_ref()
            .and_then(|preview| preview.captured_viewport_projection())
            .zip(self.editor_camera())
        else {
            return;
        };
        let painter = ui.painter().with_clip_rect(rect);
        let pixel = |ndc: DVec2| {
            Pos2::new(
                rect.left() + (ndc.x as f32 * 0.5 + 0.5) * rect.width(),
                rect.top() + (0.5 - ndc.y as f32 * 0.5) * rect.height(),
            )
        };
        for_grid_lines(
            view,
            camera,
            self.transform_settings().snap.translation,
            |segment, color| {
                painter.line_segment(segment.map(pixel), Stroke::new(1.0, color));
            },
        );
    }
}

fn for_grid_lines(
    view: ViewportProjection,
    camera: EditorCamera,
    snap: f32,
    mut emit: impl FnMut([DVec2; 2], Color32),
) {
    let extent = view.extent();
    let aspect = f64::from(extent.width) / f64::from(extent.height);
    let span = f64::from(camera.distance()) * 1.25 * aspect.max(aspect.recip());
    let snap = f64::from(snap);
    let stride = ((span / (HALF_LINES as f64 * snap)).log2().ceil()).max(0.0);
    let spacing = snap * stride.exp2();
    let center = DVec3::from_array(camera.target().map(f64::from));
    let axes = Plane::for_camera(camera).axes();
    let clip = Mat4::from_cols_array_2d(&view.clip_from_world()).as_dmat4();
    for (along, across) in [(0, 1), (1, 0)] {
        let (direction, axis_color) = axes[along];
        let offset = axes[across].0;
        let midpoint = center.dot(direction);
        let length = span + spacing.min(span);
        let start = direction * (midpoint - length);
        let end = direction * (midpoint + length);
        let first = (center.dot(offset) / spacing).round() as i64;
        for index in first - HALF_LINES..=first + HALF_LINES {
            let origin = offset * (index as f64 * spacing);
            let Some(segment) = project_segment(clip, start + origin, end + origin) else {
                continue;
            };
            let color = match index {
                0 => axis_color,
                index if index.rem_euclid(4) == 0 => Color32::from_white_alpha(65),
                _ => Color32::from_white_alpha(36),
            };
            emit(segment, color);
        }
    }
}

pub(super) fn screen_segment(rect: Rect, clip: DMat4, from: DVec3, to: DVec3) -> Option<[Pos2; 2]> {
    Some(project_segment(clip, from, to)?.map(|ndc| {
        Pos2::new(
            rect.left() + (ndc.x as f32 * 0.5 + 0.5) * rect.width(),
            rect.top() + (0.5 - ndc.y as f32 * 0.5) * rect.height(),
        )
    }))
}

fn project_segment(clip: DMat4, from: DVec3, to: DVec3) -> Option<[DVec2; 2]> {
    let from = clip * from.extend(1.0);
    let to = clip * to.extend(1.0);
    let planes = |p: DVec4| {
        [
            p.w + p.x,
            p.w - p.x,
            p.w + p.y,
            p.w - p.y,
            p.z,
            p.w - p.z,
            p.w - 1e-9,
        ]
    };
    let (mut start, mut end) = (0.0_f64, 1.0_f64);
    for (a, b) in planes(from).into_iter().zip(planes(to)) {
        if a < 0.0 {
            if b <= 0.0 {
                return None;
            }
            start = start.max(a / (a - b));
        } else if b < 0.0 {
            end = end.min(a / (a - b));
        }
    }
    if start >= end {
        return None;
    }
    // Clip before dividing by w so a line crossing the camera never wraps.
    let ndc = [start, end].map(|t| {
        let point = from.lerp(to, t);
        DVec2::new(point.x, point.y) / point.w
    });
    let length = ndc[0].distance_squared(ndc[1]);
    (length.is_finite() && length > 1e-10).then_some(ndc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_lines_crossing_the_near_plane_are_clipped_before_projection() {
        let clip = DMat4::perspective_infinite_reverse_rh(0.8, 1.6, 0.1);
        let from = DVec3::new(0.7, 0.0, 1.0);
        let to = DVec3::new(0.0, 0.0, -4.0);
        let line = project_segment(clip, from, to).unwrap();
        assert!(line[0].abs_diff_eq(DVec2::X, 1e-8));
        assert!(line[1].abs_diff_eq(DVec2::ZERO, 1e-8));
        assert!(project_segment(clip, from, from + DVec3::Y).is_none());
    }

    #[test]
    fn grid_uses_the_rendered_view_and_stays_bounded_at_extreme_snap_steps() -> anyhow::Result<()> {
        let project = zeph_render::Project::read_manifest(
            br#"{
            "version":1,"title":"Grid","default_scene":"cube",
            "scenes":[{"id":"cube","title":"Cube","background":[0,0,0],
                "geometry":{"type":"cube","spin_radians_per_second":0}}]
        }"#
            .as_slice(),
        )?;
        let mut scene = zeph_render::SceneRenderer::authored(&project, 0)?;
        let mut camera = EditorCamera::for_scene(&project.scenes[0]);
        camera.set_axis_view(EditorAxisView::Top);
        let extent = crate::preview::SIZE;
        scene.capture_viewport_projection(true);
        scene.frame_at_current_pose_with_camera(
            &project,
            extent,
            std::time::Duration::ZERO,
            &camera,
        )?;
        let view = scene.captured_viewport_projection().unwrap();
        assert_eq!(view.extent(), extent);
        for snap in [0.25, f32::MIN_POSITIVE, f32::MAX] {
            let mut count = 0;
            let mut axes = Vec::new();
            for_grid_lines(view, camera, snap, |segment, color| {
                count += 1;
                assert!(segment.iter().all(|ndc| ndc.abs().max_element() <= 1.00001));
                if matches!(color, X | Z) {
                    axes.push(color);
                }
            });
            assert!((2..=4 * HALF_LINES + 2).contains(&count));
            assert_eq!(axes, [X, Z]);
        }
        scene.capture_viewport_projection(false);
        assert!(scene.captured_viewport_projection().is_none());
        Ok(())
    }
}
