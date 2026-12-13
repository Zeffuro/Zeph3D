use eframe::egui::{self, Color32, Pos2, Rect, Stroke};
use glam::{DMat4, DVec2, DVec3, DVec4, Mat4};
use zeph_render::{EditorAxisView, EditorCamera, EditorProjection, ViewportProjection};

use super::{super::Editor, SnapSettings};

mod mask;
mod perspective;

use mask::GridMask;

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
    fn construction_grid_available(&self) -> bool {
        !self.play.active()
            && self.viewport_ascii_source().is_none()
            && !self.motion_vectors
            && self.runtime_ui_preview().is_none()
            && !self.showing_recipe_preview()
            && self
                .camera_scene()
                .is_some_and(EditorCamera::supports_scene)
    }

    pub(in super::super) fn construction_grid_requested(&self) -> bool {
        self.extensions.current().construction_grid && self.construction_grid_available()
    }

    pub(super) fn construction_grid_toggle(&mut self, ui: &mut egui::Ui) -> Option<GridReadout> {
        if !self.construction_grid_available() {
            return None;
        }
        let mut enabled = self.extensions.current().construction_grid;
        if ui
            .checkbox(&mut enabled, "Grid")
            .on_hover_text("Show the construction grid and its line spacing")
            .changed()
            && let Err(error) = self.set_workspace_construction_grid(enabled)
        {
            self.error = Some(format!("Construction grid: {error:#}"));
        }
        // The current projection arrives after layout. Zoom must not reflow the toolbar.
        let size = ui
            .painter()
            .layout_no_wrap(
                "0.001 units".into(),
                egui::TextStyle::Small.resolve(ui.style()),
                ui.visuals().text_color(),
            )
            .size();
        Some(GridReadout(ui.allocate_space(size).1))
    }

    pub(in super::super) fn construction_grid_plane(&self) -> Option<&'static str> {
        if self.construction_grid_requested() {
            Some(Plane::for_camera(self.editor_camera()?).name())
        } else {
            None
        }
    }

    pub(super) fn draw_construction_grid(
        &self,
        ui: &mut egui::Ui,
        rect: Rect,
        readout: GridReadout,
    ) {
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
        let Some(scale) = GridScale::new(view, camera, self.transform_settings().snap) else {
            return;
        };
        let mut mask = GridMask::new(self.scene_hud(rect));
        if camera.projection() == EditorProjection::Perspective {
            let mesh = perspective::mesh(view, camera, scale, rect, &mut mask);
            if !mesh.is_empty() {
                painter.add(egui::Shape::mesh(mesh));
            }
        } else {
            for_grid_lines(view, camera, scale, |segment, color| {
                let line = segment.map(pixel);
                for span in mask.visible(line) {
                    let points = span.map(|t| line[0].lerp(line[1], t as f32));
                    painter.line_segment(points, Stroke::new(1.0, color));
                }
            });
        }
        let label = scale.label(
            self.camera_scene()
                .is_some_and(zeph_render::Scene::supports_physics_2d),
        );
        readout.show(ui, label);
    }
}

pub(super) struct GridReadout(Rect);

impl GridReadout {
    pub(super) fn show(self, ui: &mut egui::Ui, label: String) {
        let response = ui.place(
            self.0,
            egui::Label::new(egui::RichText::new(&label).small()).truncate(),
        );
        response.ctx.accesskit_node_builder(response.id, |node| {
            node.set_value(format!("Grid spacing {label}"));
        });
    }
}

#[derive(Clone, Copy)]
struct GridScale {
    span: f64,
    spacing: f64,
}

impl GridScale {
    fn new(view: ViewportProjection, camera: EditorCamera, snap: SnapSettings) -> Option<Self> {
        let clip = Mat4::from_cols_array_2d(&view.clip_from_world()).as_dmat4();
        let center = DVec3::from_array(camera.target().map(f64::from));
        let w = clip.row(3).dot(center.extend(1.0));
        let scale_x = clip.row(0).truncate().length();
        let scale_y = clip.row(1).truncate().length();
        let span = 3.0 * w / scale_x.min(scale_y);
        if !span.is_finite() || span <= 0.0 {
            return None;
        }
        let mut spacing_limit = span / HALF_LINES as f64;
        if camera.projection() == EditorProjection::Perspective
            && let Some(footprint) = perspective::Footprint::new(clip, Plane::for_camera(camera))
        {
            spacing_limit = spacing_limit.max(footprint.minimum_spacing());
        }
        let base = if snap.enabled {
            f64::from(snap.translation)
        } else {
            1.0
        };
        let stride = (spacing_limit / base).log2().ceil().max(0.0);
        Some(Self {
            span,
            spacing: base * stride.exp2(),
        })
    }

    fn label(self, xy: bool) -> String {
        let spacing = self.spacing as f32;
        let suffix = if !xy {
            "m"
        } else if spacing == 1.0 {
            "unit"
        } else {
            "units"
        };
        if (0.001..100_000.0).contains(&spacing) {
            format!("{spacing} {suffix}")
        } else {
            format!("{spacing:e} {suffix}")
        }
    }
}

fn for_grid_lines(
    view: ViewportProjection,
    camera: EditorCamera,
    scale: GridScale,
    mut emit: impl FnMut([DVec2; 2], Color32),
) {
    let GridScale { span, spacing } = scale;
    let center = DVec3::from_array(camera.target().map(f64::from));
    let axes = Plane::for_camera(camera).axes();
    let mut clip = Mat4::from_cols_array_2d(&view.clip_from_world()).as_dmat4();
    if camera.axis_view().is_some() {
        // An axis grid is a ruler in the view plane. Panning its depth outside
        // the scene camera's near/far range must not clip the ruler away.
        for column in [
            &mut clip.x_axis,
            &mut clip.y_axis,
            &mut clip.z_axis,
            &mut clip.w_axis,
        ] {
            column.z = 0.5 * column.w;
        }
    }
    for (along, across) in [(0, 1), (1, 0)] {
        let (direction, axis_color) = axes[along];
        let offset = axes[across].0;
        let midpoint = center.dot(direction);
        let length = span + spacing.min(span);
        let start = direction * (midpoint - length);
        let end = direction * (midpoint + length);
        let first = (center.dot(offset) / spacing).round() as i64;
        for index in first.saturating_sub(HALF_LINES)..=first.saturating_add(HALF_LINES) {
            let origin = offset * (index as f64 * spacing);
            let Some(segment) = project_segment(clip, start + origin, end + origin) else {
                continue;
            };
            let color = line_color(axis_color, index == 0, index.rem_euclid(4) == 0);
            emit(segment, color);
        }
    }
}

fn line_color(axis_color: Color32, is_axis: bool, is_major: bool) -> Color32 {
    if is_axis {
        axis_color
    } else if is_major {
        Color32::from_white_alpha(65)
    } else {
        Color32::from_white_alpha(36)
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
        let [left, right, bottom, top, far, near] = clip_planes(p);
        [left, right, bottom, top, far, near, p.w - 1e-9]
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

fn clip_planes(p: DVec4) -> [f64; 6] {
    [p.w + p.x, p.w - p.x, p.w + p.y, p.w - p.y, p.z, p.w - p.z]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use zeph_render::{EditorProjection, Project, SceneRenderer};

    pub(super) fn blank_project() -> anyhow::Result<Project> {
        Project::read_manifest(
            br#"{
            "version":1,"title":"Grid","default_scene":"blank",
            "scenes":[{"id":"blank","title":"Blank","background":[0,0,0],
                "geometry":{"type":"entities","entities":[]}}]
        }"#
            .as_slice(),
        )
    }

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
    fn grid_spacing_tracks_the_rendered_camera_lens() -> anyhow::Result<()> {
        let project = blank_project()?;
        let mut scene = SceneRenderer::authored(&project, 0)?;
        let camera = EditorCamera::for_scene(&project.scenes[0]);
        let extent = crate::preview::SIZE;
        let snap = SnapSettings::default();
        scene.capture_viewport_projection(true);
        scene.frame_at_current_pose_with_camera(&project, extent, Duration::ZERO, &camera)?;
        let view = scene.captured_viewport_projection().unwrap();
        assert_eq!(
            GridScale::new(view, camera, snap).unwrap().label(false),
            "1 m"
        );

        for (projection, height, fov, expected) in [
            (EditorProjection::Orthographic, Some(2.0), None, "1 m"),
            (EditorProjection::Orthographic, Some(76.0), None, "8 m"),
            (EditorProjection::Perspective, None, Some(20.0), "1 m"),
            (EditorProjection::Perspective, None, Some(90.0), "4 m"),
        ] {
            let camera = EditorCamera::from_pose(zeph_render::CameraPose {
                projection,
                distance: 18.0,
                orthographic_height: height,
                fov_y_degrees: fov,
                ..camera.pose()
            })?;
            scene.frame_at_current_pose_with_camera(&project, extent, Duration::ZERO, &camera)?;
            let view = scene.captured_viewport_projection().unwrap();
            assert_eq!(
                GridScale::new(view, camera, snap).unwrap().label(false),
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn axis_grid_survives_navigation_beyond_the_world_plane_in_both_directions()
    -> anyhow::Result<()> {
        let project = blank_project()?;
        let mut scene = SceneRenderer::authored(&project, 0)?;
        scene.capture_viewport_projection(true);
        for axis in [
            EditorAxisView::Front,
            EditorAxisView::Back,
            EditorAxisView::Top,
            EditorAxisView::Bottom,
            EditorAxisView::Left,
            EditorAxisView::Right,
        ] {
            for depth in [-256.0, 256.0] {
                let mut camera = EditorCamera::for_scene(&project.scenes[0]);
                camera.set_axis_view(axis);
                camera.fly([0.0; 2], [0.0, 0.0, depth])?;
                scene.frame_at_current_pose_with_camera(
                    &project,
                    crate::preview::SIZE,
                    Duration::ZERO,
                    &camera,
                )?;
                let view = scene.captured_viewport_projection().unwrap();
                assert!(view.project([0.0; 3]).is_none());
                let scale = GridScale::new(view, camera, SnapSettings::default()).unwrap();
                let mut directions = [0; 2];
                for_grid_lines(view, camera, scale, |line, _| {
                    let delta = (line[1] - line[0]).abs();
                    if delta.x > 1.99 {
                        directions[0] += 1;
                    }
                    if delta.y > 1.99 {
                        directions[1] += 1;
                    }
                });
                assert!(
                    directions.iter().all(|count| *count >= 3),
                    "{axis:?} {depth} {directions:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn grid_uses_the_rendered_view_and_stays_bounded_at_extreme_snap_steps() -> anyhow::Result<()> {
        let project = blank_project()?;
        let mut scene = SceneRenderer::authored(&project, 0)?;
        let mut camera = EditorCamera::for_scene(&project.scenes[0]);
        camera.set_axis_view(EditorAxisView::Top);
        let extent = crate::preview::SIZE;
        scene.capture_viewport_projection(true);
        scene.frame_at_current_pose_with_camera(&project, extent, Duration::ZERO, &camera)?;
        let view = scene.captured_viewport_projection().unwrap();
        assert_eq!(view.extent(), extent);
        let snap = SnapSettings {
            translation: 0.75,
            ..Default::default()
        };
        let scale = GridScale::new(view, camera, snap).unwrap();
        assert_eq!(scale.label(false), "1 m");
        assert_eq!(scale.label(true), "1 unit");
        let [pixel_x, _] = view.project([1.0, 0.0, 0.0]).unwrap();
        let ndc_x = pixel_x * 2.0 / f64::from(extent.width) - 1.0;
        let mut line_at_one_metre = false;
        for_grid_lines(view, camera, scale, |line, _| {
            line_at_one_metre |= line.iter().all(|ndc| (ndc.x - ndc_x).abs() < 1e-6);
        });
        assert!(line_at_one_metre);

        let snap = SnapSettings {
            enabled: true,
            ..snap
        };
        assert_eq!(
            GridScale::new(view, camera, snap).unwrap().label(false),
            "0.75 m"
        );
        let mut zoomed = camera;
        zoomed.dolly(-20.0)?;
        scene.frame_at_current_pose_with_camera(&project, extent, Duration::ZERO, &zoomed)?;
        let zoomed_view = scene.captured_viewport_projection().unwrap();
        let scale = GridScale::new(zoomed_view, zoomed, snap).unwrap();
        assert!(scale.spacing > f64::from(snap.translation));
        assert_eq!(scale.spacing % f64::from(snap.translation), 0.0);
        assert_eq!(scale.label(true), format!("{} units", scale.spacing));

        for snap in [0.25, f32::MIN_POSITIVE, f32::MAX] {
            let scale = GridScale::new(
                view,
                camera,
                SnapSettings {
                    enabled: true,
                    translation: snap,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut count = 0;
            let mut axes = Vec::new();
            for_grid_lines(view, camera, scale, |segment, color| {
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
