use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2, pos2, vec2};
use glam::{DMat3, DVec3, Mat4, Vec3};

use super::transform::{Edit, TransformOperation, TransformTool};

const AXES: [Color32; 3] = [
    Color32::from_rgb(240, 104, 104),
    Color32::from_rgb(116, 218, 142),
    Color32::from_rgb(108, 170, 249),
];
const PLANES: [(usize, usize); 3] = [(0, 1), (1, 2), (2, 0)];
const LENGTH: f32 = 64.0;
const HIT_RADIUS: f32 = 6.0;
const RING_SEGMENTS: usize = 48;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    Axis(usize),
    Plane(usize, usize),
    Center,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct View {
    pub rect: Rect,
    clip: Mat4,
}

impl View {
    pub fn new(rect: Rect, clip: [[f32; 4]; 4]) -> Self {
        Self {
            rect,
            clip: Mat4::from_cols_array_2d(&clip),
        }
    }

    fn ray(self, pointer: Pos2) -> Option<Ray> {
        let ndc = vec2(
            (pointer.x - self.rect.min.x) / self.rect.width() * 2.0 - 1.0,
            1.0 - (pointer.y - self.rect.min.y) / self.rect.height() * 2.0,
        );
        let world_from_clip = self.clip.inverse();
        let unproject = |depth| {
            let point = world_from_clip * glam::vec4(ndc.x, ndc.y, depth, 1.0);
            (point.w.abs() > f32::EPSILON).then(|| point.truncate() / point.w)
        };
        let near = unproject(1.0)?;
        let mid = unproject(0.5)?;
        let direction = (mid - near).try_normalize()?;
        near.is_finite().then_some(Ray {
            origin: near,
            direction,
        })
    }

    pub(super) fn ground_hit(self, pointer: Pos2) -> Option<[f32; 3]> {
        self.ray(pointer)?
            .intersect_plane(Vec3::ZERO, Vec3::Y)
            .map(|hit| hit.to_array())
    }

    pub(super) fn xy_plane_hit(self, pointer: Pos2) -> Option<[f32; 3]> {
        let hit = self.ray(pointer)?.intersect_plane(Vec3::ZERO, Vec3::Z)?;
        Some([hit.x, hit.y, 0.0])
    }

    pub(super) fn focus_plane_hit(self, pointer: Pos2, focus: [f32; 3]) -> Option<[f32; 3]> {
        let normal = self.ray(self.rect.center())?.direction;
        self.ray(pointer)?
            .intersect_plane(Vec3::from_array(focus), normal)
            .map(|hit| hit.to_array())
    }

    pub fn overlay(self, pivot: DVec3, basis: DMat3, tool: TransformTool) -> Option<Overlay> {
        let pivot = pivot.as_vec3();
        let clip = self.clip * pivot.extend(1.0);
        if !clip.is_finite() || clip.w <= f32::EPSILON || clip.z < 0.0 || clip.z > clip.w {
            return None;
        }
        let center = pos2(
            self.rect.min.x + (clip.x / clip.w + 1.0) * self.rect.width() * 0.5,
            self.rect.min.y + (1.0 - clip.y / clip.w) * self.rect.height() * 0.5,
        );
        if !self.rect.contains(center) {
            return None;
        }
        let axes: [Vec2; 3] = std::array::from_fn(|index| {
            let derivative = self.clip * basis.col(index).as_vec3().extend(0.0);
            let denominator = clip.w * clip.w;
            vec2(
                (derivative.x * clip.w - clip.x * derivative.w) / denominator
                    * self.rect.width()
                    * 0.5,
                (clip.y * derivative.w - derivative.y * clip.w) / denominator
                    * self.rect.height()
                    * 0.5,
            )
        });
        let max_length = axes
            .iter()
            .map(|axis| axis.length())
            .fold(0.0_f32, f32::max);
        if max_length <= f32::EPSILON || !max_length.is_finite() {
            return None;
        }
        Some(Overlay {
            center,
            axes: axes.map(|axis| axis * (LENGTH / max_length)),
            tool,
        })
    }

    pub fn begin(
        self,
        pivot: DVec3,
        basis: DMat3,
        tool: TransformTool,
        pointer: Pos2,
    ) -> Option<Drag> {
        if !self.rect.contains(pointer) {
            return None;
        }
        let overlay = self.overlay(pivot, basis, tool)?;
        let handle = overlay.hit(pointer)?;
        let motion = match (tool, handle) {
            (TransformTool::Move, _) => {
                let ray = self.ray(pointer)?;
                let normal = match handle {
                    Handle::Axis(index) => {
                        let axis = basis.col(index).as_vec3();
                        (ray.direction - axis * ray.direction.dot(axis)).try_normalize()?
                    }
                    Handle::Plane(first, second) => {
                        basis.col(first).cross(basis.col(second)).as_vec3()
                    }
                    Handle::Center => ray.direction,
                };
                Motion::Move {
                    normal,
                    anchor: ray.intersect_plane(pivot.as_vec3(), normal)?,
                }
            }
            (TransformTool::Rotate, Handle::Axis(index)) => {
                let ring = overlay.ring(index);
                Motion::Rotate {
                    ring,
                    previous: ring.angle(pointer)?,
                    radians: 0.0,
                }
            }
            (TransformTool::Scale, Handle::Axis(index)) => {
                let axis = overlay.axes[index];
                Motion::Scale(axis / axis.length_sq())
            }
            (TransformTool::Scale, Handle::Center) => {
                Motion::Scale(vec2(1.0, -1.0).normalized() / LENGTH)
            }
            _ => return None,
        };
        Some(Drag {
            view: self,
            pivot,
            basis,
            origin: pointer,
            handle,
            motion,
            edit: None,
        })
    }
}

#[derive(Clone, Copy)]
struct Ray {
    origin: Vec3,
    direction: Vec3,
}

impl Ray {
    fn intersect_plane(self, point: Vec3, normal: Vec3) -> Option<Vec3> {
        let denominator = normal.dot(self.direction);
        if denominator.abs() < 0.001 {
            return None;
        }
        let time = normal.dot(point - self.origin) / denominator;
        let hit = self.origin + self.direction * time;
        (time >= 0.0 && hit.is_finite()).then_some(hit)
    }
}

pub(super) struct Drag {
    pub view: View,
    pivot: DVec3,
    basis: DMat3,
    origin: Pos2,
    handle: Handle,
    motion: Motion,
    pub edit: Option<Edit>,
}

enum Motion {
    Move {
        normal: Vec3,
        anchor: Vec3,
    },
    Rotate {
        ring: Ring,
        previous: f32,
        radians: f32,
    },
    Scale(Vec2),
}

impl Drag {
    pub fn display_pivot(&self) -> DVec3 {
        match self.edit {
            Some(Edit::Move(offset)) => self.pivot + offset,
            _ => self.pivot,
        }
    }

    pub fn operation(&mut self, pointer: Pos2) -> Option<TransformOperation> {
        match &mut self.motion {
            Motion::Move { normal, anchor } => {
                let hit = self
                    .view
                    .ray(pointer)?
                    .intersect_plane(self.pivot.as_vec3(), *normal)?;
                let mut local = self.basis.transpose() * (hit - *anchor).as_dvec3();
                match self.handle {
                    Handle::Axis(axis) => {
                        let component = local[axis];
                        local = DVec3::ZERO;
                        local[axis] = component;
                    }
                    Handle::Plane(first, second) => local[3 - first - second] = 0.0,
                    Handle::Center => {}
                }
                Some(TransformOperation::Translate {
                    delta: local.as_vec3().to_array(),
                })
            }
            Motion::Rotate {
                ring,
                previous,
                radians,
            } => {
                let Handle::Axis(axis) = self.handle else {
                    return None;
                };
                let angle = ring.angle(pointer)?;
                let delta = angle - *previous;
                *radians += delta.sin().atan2(delta.cos());
                *previous = angle;
                Some(TransformOperation::Rotate {
                    axis,
                    degrees: radians.to_degrees(),
                })
            }
            Motion::Scale(direction) => {
                let factor = 1.0 + (pointer - self.origin).dot(*direction);
                let mut factors = [factor; 3];
                if let Handle::Axis(axis) = self.handle {
                    factors = [1.0; 3];
                    factors[axis] = factor;
                }
                Some(TransformOperation::Scale { factors })
            }
        }
    }
}

pub(super) struct Overlay {
    center: Pos2,
    axes: [Vec2; 3],
    tool: TransformTool,
}

impl Overlay {
    pub(super) fn draw_pending_move(&self, painter: &egui::Painter, origin: &Self, color: Color32) {
        if self.center != origin.center {
            painter.line_segment([origin.center, self.center], Stroke::new(1.0, color));
            painter.circle_stroke(self.center, 13.0, Stroke::new(1.5, color));
        }
    }

    fn plane(&self, a: usize, b: usize) -> Option<[Pos2; 4]> {
        let (u, v) = (self.axes[a], self.axes[b]);
        let area = cross(u, v).abs();
        if area < 320.0 {
            return None;
        }
        let corner = |u_scale, v_scale| self.center + u * u_scale + v * v_scale;
        Some([
            corner(0.18, 0.18),
            corner(0.36, 0.18),
            corner(0.36, 0.36),
            corner(0.18, 0.36),
        ])
    }

    fn ring(&self, axis: usize) -> Ring {
        let mut radii = [
            self.axes[(axis + 1) % 3] * 0.9,
            self.axes[(axis + 2) % 3] * 0.9,
        ];
        let major = usize::from(radii[1].length_sq() > radii[0].length_sq());
        let minor = 1 - major;
        let u = radii[major].normalized();
        let perpendicular = vec2(-u.y, u.x);
        let width = radii[minor].dot(perpendicular);
        if width.abs() < 9.0 {
            // Keep the ring targetable even when the camera is in its plane.
            radii[minor] += perpendicular * (9.0_f32.copysign(width) - width);
        }
        Ring {
            center: self.center,
            radii,
        }
    }

    fn hit(&self, pointer: Pos2) -> Option<Handle> {
        if self.tool == TransformTool::Rotate {
            return (0..3)
                .map(|axis| (axis, self.ring(axis).distance(pointer)))
                .filter(|&(_, distance)| distance <= HIT_RADIUS)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(axis, _)| Handle::Axis(axis));
        }
        if pointer.distance(self.center) <= HIT_RADIUS {
            return Some(Handle::Center);
        }
        if self.tool == TransformTool::Move {
            for (a, b) in PLANES {
                if self
                    .plane(a, b)
                    .is_some_and(|polygon| inside_polygon(pointer, polygon))
                {
                    return Some(Handle::Plane(a, b));
                }
            }
        }
        self.axes
            .iter()
            .enumerate()
            .filter(|(_, axis)| axis.length_sq() > 100.0)
            .map(|(index, axis)| {
                (
                    index,
                    segment_distance(pointer, self.center, self.center + *axis),
                )
            })
            .filter(|&(_, distance)| distance <= HIT_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| Handle::Axis(index))
    }

    pub fn hits(&self, pointer: Pos2) -> bool {
        self.hit(pointer).is_some()
    }

    #[cfg(test)]
    pub(super) fn axis_target(&self, index: usize) -> Option<(Pos2, Vec2)> {
        let axis = self.axes[index];
        let tip = self.center + axis;
        (self.hit(tip) == Some(Handle::Axis(index))).then_some((tip, axis))
    }

    #[cfg(test)]
    pub(super) fn ring_path(&self, axis: usize) -> Option<[Pos2; RING_SEGMENTS]> {
        let mut points = self.ring(axis).points();
        let start = points
            .iter()
            .position(|&point| self.hit(point) == Some(Handle::Axis(axis)))?;
        points.rotate_left(start);
        Some(points)
    }

    pub fn draw(
        &self,
        painter: &egui::Painter,
        pointer: Option<Pos2>,
        active: Option<&Drag>,
    ) -> bool {
        let highlight = active
            .map(|drag| drag.handle)
            .or_else(|| pointer.and_then(|point| self.hit(point)));
        if self.tool == TransformTool::Rotate {
            for (index, color) in AXES.into_iter().enumerate() {
                let width = if highlight == Some(Handle::Axis(index)) {
                    3.0
                } else {
                    2.0
                };
                let mut points = self.ring(index).points().to_vec();
                points.push(points[0]);
                painter.add(egui::Shape::line(points, Stroke::new(width, color)));
            }
            return highlight.is_some();
        }
        if self.tool == TransformTool::Move {
            for (a, b) in PLANES {
                if let Some(quad) = self.plane(a, b) {
                    let active = highlight == Some(Handle::Plane(a, b));
                    let fill = AXES[3 - a - b].gamma_multiply(if active { 0.75 } else { 0.30 });
                    painter.add(egui::Shape::convex_polygon(
                        quad.to_vec(),
                        fill,
                        Stroke::NONE,
                    ));
                }
            }
        }
        for (index, axis) in self.axes.iter().enumerate() {
            if axis.length_sq() <= 100.0 {
                continue;
            }
            let active = highlight == Some(Handle::Axis(index));
            let end = self.center + *axis;
            painter.line_segment(
                [self.center, end],
                Stroke::new(if active { 3.0 } else { 2.0 }, AXES[index]),
            );
            if self.tool == TransformTool::Scale {
                painter.rect_filled(
                    Rect::from_center_size(end, Vec2::splat(8.0)),
                    1.0,
                    AXES[index],
                );
            } else {
                painter.circle_filled(end, 4.0, AXES[index]);
            }
        }
        let color = if highlight == Some(Handle::Center) {
            Color32::WHITE
        } else {
            Color32::LIGHT_GRAY
        };
        if self.tool == TransformTool::Scale {
            painter.rect_filled(
                Rect::from_center_size(self.center, Vec2::splat(8.0)),
                1.0,
                color,
            );
        } else {
            painter.circle_stroke(self.center, 4.0, Stroke::new(1.75, color));
        }
        highlight.is_some()
    }
}

#[derive(Clone, Copy)]
struct Ring {
    center: Pos2,
    radii: [Vec2; 2],
}

impl Ring {
    fn points(self) -> [Pos2; RING_SEGMENTS] {
        std::array::from_fn(|index| {
            let angle = index as f32 * std::f32::consts::TAU / RING_SEGMENTS as f32;
            self.center + self.radii[0] * angle.cos() + self.radii[1] * angle.sin()
        })
    }

    fn angle(self, pointer: Pos2) -> Option<f32> {
        let relative = pointer - self.center;
        let [u, v] = self.radii;
        let determinant = cross(u, v);
        let x = cross(relative, v) / determinant;
        let y = cross(u, relative) / determinant;
        (x.is_finite() && y.is_finite() && x.hypot(y) > 0.025).then(|| y.atan2(x))
    }

    fn distance(self, pointer: Pos2) -> f32 {
        let points = self.points();
        (0..RING_SEGMENTS)
            .map(|index| {
                segment_distance(pointer, points[index], points[(index + 1) % RING_SEGMENTS])
            })
            .fold(f32::INFINITY, f32::min)
    }
}

fn segment_distance(point: Pos2, start: Pos2, end: Pos2) -> f32 {
    let edge = end - start;
    let relative = point - start;
    let along = (relative.dot(edge) / edge.length_sq()).clamp(0.0, 1.0);
    (relative - edge * along).length()
}

fn cross(a: Vec2, b: Vec2) -> f32 {
    a.x * b.y - a.y * b.x
}

fn inside_polygon(point: Pos2, polygon: [Pos2; 4]) -> bool {
    let sides: [f32; 4] = std::array::from_fn(|index| {
        let edge = polygon[(index + 1) % 4] - polygon[index];
        cross(edge, point - polygon[index])
    });
    sides.iter().all(|side| *side >= 0.0) || sides.iter().all(|side| *side <= 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        View::new(
            Rect::from_min_size(Pos2::ZERO, vec2(200.0, 200.0)),
            Mat4::IDENTITY.to_cols_array_2d(),
        )
    }

    #[test]
    fn move_axis_uses_the_captured_camera_and_constraint() {
        let view = view();
        let pivot = DVec3::new(0.0, 0.0, 0.4);
        let mut drag = view
            .begin(
                pivot,
                DMat3::IDENTITY,
                TransformTool::Move,
                pos2(147.0, 100.0),
            )
            .unwrap();
        assert!(drag.handle == Handle::Axis(0));
        let Some(TransformOperation::Translate { delta }) = drag.operation(pos2(177.0, 118.0))
        else {
            panic!("expected axis translation");
        };
        assert!((Vec3::from_array(delta) - Vec3::new(0.30, 0.0, 0.0)).length() < 1e-5);
        assert!(
            view.begin(
                pivot,
                DMat3::IDENTITY,
                TransformTool::Move,
                pos2(-5.0, 110.0)
            )
            .is_none()
        );
    }

    #[test]
    fn rotate_ring_preserves_angle_through_the_branch_cut() {
        let view = view();
        let pivot = DVec3::new(0.0, 0.0, 0.4);
        let overlay = view
            .overlay(pivot, DMat3::IDENTITY, TransformTool::Rotate)
            .unwrap();
        let ring = overlay.ring(2);
        let point =
            |angle: f32| ring.center + ring.radii[0] * angle.cos() + ring.radii[1] * angle.sin();
        let mut drag = view
            .begin(pivot, DMat3::IDENTITY, TransformTool::Rotate, point(2.6))
            .unwrap();
        assert!(drag.handle == Handle::Axis(2));
        let Some(TransformOperation::Rotate { axis, degrees }) = drag.operation(point(-2.6)) else {
            panic!("expected ring rotation");
        };
        assert_eq!(axis, 2);
        assert!((degrees - (std::f32::consts::TAU - 5.2).to_degrees()).abs() < 1e-4);
        assert!(overlay.ring(0).angle(overlay.ring(0).points()[6]).is_some());
    }

    #[test]
    fn scale_handles_distinguish_axis_and_uniform_drag() {
        let view = view();
        let pivot = DVec3::new(0.0, 0.0, 0.4);
        let mut axis = view
            .begin(
                pivot,
                DMat3::IDENTITY,
                TransformTool::Scale,
                pos2(164.0, 100.0),
            )
            .unwrap();
        let mut center = view
            .begin(
                pivot,
                DMat3::IDENTITY,
                TransformTool::Scale,
                pos2(100.0, 100.0),
            )
            .unwrap();
        let Some(TransformOperation::Scale { factors }) = axis.operation(pos2(196.0, 80.0)) else {
            panic!("expected axis scale");
        };
        assert_eq!(factors, [1.5, 1.0, 1.0]);
        let Some(TransformOperation::Scale { factors }) = center.operation(pos2(132.0, 68.0))
        else {
            panic!("expected uniform scale");
        };
        assert!(
            factors
                .into_iter()
                .all(|factor| (factor - 1.7071068).abs() < 1e-5)
        );
    }
}
