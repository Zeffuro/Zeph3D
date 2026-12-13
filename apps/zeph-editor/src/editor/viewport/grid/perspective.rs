use eframe::egui::{Color32, Mesh, Pos2, Rect, pos2};
use glam::{DMat4, DVec2, DVec3, DVec4, Mat4};
use zeph_render::{EditorCamera, ViewportProjection};

use super::{GridMask, GridScale, Plane, clip_planes, line_color};

#[cfg(test)]
mod tests;

// Each level omits coarser lines. Four levels and nine offsets per side
// retain the same 98-line budget as the orthographic ruler.
const LEVELS: u32 = 4;
const HALF_LINES: i64 = 9;
const FADE_DEPTH: f64 = 0.62;
const FADE_SPACING: [f64; 2] = [1.5, 4.0];

pub(super) fn mesh(
    view: ViewportProjection,
    camera: EditorCamera,
    scale: GridScale,
    rect: Rect,
    mask: &mut GridMask,
) -> Mesh {
    let mut mesh = Mesh::default();
    let viewport = DVec2::new(f64::from(rect.width()), -f64::from(rect.height())) * 0.5;
    for_lines(view, camera, scale, |line| {
        line.paint(viewport, rect.center(), &mut mesh, mask);
    });
    mesh
}

fn for_lines(
    view: ViewportProjection,
    camera: EditorCamera,
    scale: GridScale,
    mut emit: impl FnMut(Line),
) {
    let clip = Mat4::from_cols_array_2d(&view.clip_from_world()).as_dmat4();
    let plane = Plane::for_camera(camera);
    let Some(footprint) = Footprint::new(clip, plane) else {
        return;
    };
    let axes = plane.axes();
    for level in 0..LEVELS {
        let spacing = scale.spacing * f64::from(1 << level);
        let max_depth = footprint.max_depth(spacing);
        let fade_depth = interpolate([footprint.min_depth, max_depth], FADE_DEPTH);
        for (along, across) in [(0, 1), (1, 0)] {
            let (axis, axis_color) = axes[along];
            let offset = axes[across].0;
            let direction = clip * axis.extend(0.0);
            let step = (clip * offset.extend(0.0)) * spacing;
            let first = footprint.middle_index(across, max_depth, spacing);
            for index in first.saturating_sub(HALF_LINES)..=first.saturating_add(HALF_LINES) {
                if level + 1 < LEVELS && index.rem_euclid(2) == 0 {
                    continue;
                }
                let origin = clip.w_axis + step * index as f64;
                let Some(segment) = clip_line(origin, direction, max_depth) else {
                    continue;
                };
                let axis = index == 0;
                let major = level >= 2;
                emit(Line {
                    segment,
                    neighbors: (!axis).then(|| (origin - step, origin + step, direction)),
                    color: line_color(axis_color, axis, major),
                    max_depth,
                    fade_depth,
                });
            }
        }
    }
}

pub(super) struct Footprint {
    eye: DVec3,
    axes: [DVec3; 2],
    min_depth: f64,
    slopes: [[f64; 2]; 2],
}

impl Footprint {
    pub(super) fn new(clip: DMat4, plane: Plane) -> Option<Self> {
        // A perspective eye projects to x = y = w = 0.
        let eye = clip.inverse().z_axis;
        let eye = eye.truncate() / eye.w;
        let axes = plane.axes().map(|(axis, _)| axis);
        let normal = axes[0].cross(axes[1]);
        let forward = clip.row(3).truncate();
        let horizontal = clip.row(0).truncate();
        let vertical = clip.row(1).truncate();
        let horizontal = horizontal / horizontal.length_squared();
        let vertical = vertical / vertical.length_squared();
        let spread = |axis| horizontal.dot(axis).abs() + vertical.dot(axis).abs();
        let plane_distance = eye.dot(normal);
        let toward_plane = spread(normal) - plane_distance.signum() * forward.dot(normal);
        let min_depth = if plane_distance == 0.0 {
            0.0
        } else if toward_plane > 0.0 {
            plane_distance.abs() / toward_plane
        } else {
            return None;
        };
        (eye.is_finite() && min_depth.is_finite()).then(|| Self {
            eye,
            axes,
            min_depth,
            slopes: axes.map(|axis| {
                [
                    forward.dot(axis) - spread(axis),
                    forward.dot(axis) + spread(axis),
                ]
            }),
        })
    }

    pub(super) fn minimum_spacing(&self) -> f64 {
        self.slopes
            .map(|[low, high]| (high - low) * self.min_depth)
            .into_iter()
            .fold(0.0, f64::max)
            / (HALF_LINES as f64 * 2.0 - 1.0)
    }

    fn max_depth(&self, spacing: f64) -> f64 {
        // Grow the frustum slice only while both coordinate ranges fit the line budget.
        let width = HALF_LINES as f64 * 2.0 * spacing;
        self.slopes
            .map(|[low, high]| {
                let grown = high.max(0.0) - low.min(0.0);
                self.min_depth + (width - (high - low) * self.min_depth) / grown
            })
            .into_iter()
            .fold(f64::INFINITY, f64::min)
    }

    fn middle_index(&self, across: usize, max_depth: f64, spacing: f64) -> i64 {
        let [low, high] = self.slopes[across];
        let min = (low * max_depth).min(low * self.min_depth);
        let max = (high * max_depth).max(high * self.min_depth);
        ((self.eye.dot(self.axes[across]) + (min + max) * 0.5) / spacing).round() as i64
    }
}

struct Line {
    segment: [DVec4; 2],
    neighbors: Option<(DVec4, DVec4, DVec4)>,
    color: Color32,
    max_depth: f64,
    fade_depth: f64,
}

impl Line {
    fn paint(self, viewport: DVec2, center: Pos2, mesh: &mut Mesh, mask: &mut GridMask) {
        let raster = |p: DVec4| (p.truncate().truncate() * viewport).extend(p.w);
        let points = self.segment.map(|p| raster(p).truncate() / p.w);
        let pixels = points.map(|p| center + pos2(p.x as f32, p.y as f32).to_vec2());
        let delta = pixels[1] - pixels[0];
        if !delta.is_finite() || delta.length_sq() < 0.01 {
            return;
        }

        let distances = self.neighbors.map(|(first, second, direction)| {
            [first, second].map(|origin| {
                let neighbor = raster(origin).cross(raster(direction));
                let length = neighbor.truncate().length();
                points.map(|point| {
                    if length > 0.0 {
                        (neighbor.dot(point.extend(1.0)) / length).abs()
                    } else {
                        FADE_SPACING[1]
                    }
                })
            })
        });
        let inverse_depth = self.segment.map(|p| p.w.recip());
        let [depth_start, depth_end] = [self.fade_depth.recip(), self.max_depth.recip()];
        let [spacing_start, spacing_end] = FADE_SPACING;
        let mut stops = [0.0; 11];
        stops[..5].copy_from_slice(&[
            0.0,
            1.0,
            position(inverse_depth, depth_start),
            position(inverse_depth, (depth_start + depth_end) * 0.5),
            position(inverse_depth, depth_end),
        ]);
        if let Some(distances) = distances {
            for (pair, stops) in distances.into_iter().zip(stops[5..].as_chunks_mut::<3>().0) {
                for (value, stop) in [
                    spacing_start,
                    (spacing_start + spacing_end) * 0.5,
                    spacing_end,
                ]
                .into_iter()
                .zip(stops)
                {
                    *stop = position(pair, value);
                }
            }
        }
        stops.sort_unstable_by(f64::total_cmp);
        let stops = stops.map(|t| {
            let depth_alpha = smoothstep(depth_end, depth_start, interpolate(inverse_depth, t));
            let spacing_alpha = distances.map_or(1.0, |[a, b]| {
                smoothstep(
                    spacing_start,
                    spacing_end,
                    interpolate(a, t).min(interpolate(b, t)),
                )
            });
            let color = self
                .color
                .gamma_multiply((depth_alpha * spacing_alpha) as f32);
            (t, color)
        });
        if stops
            .iter()
            .all(|(_, color)| *color == Color32::TRANSPARENT)
        {
            return;
        }
        let normal = delta.normalized().rot90();
        for range in mask.visible(pixels) {
            let mut previous = None;
            for (t, color) in clipped_stops(&stops, range) {
                if previous == Some(t) {
                    continue;
                }
                let point = pixels[0] + delta * t as f32;
                let row = mesh.vertices.len() as u32;
                mesh.colored_vertex(point - normal, Color32::TRANSPARENT);
                mesh.colored_vertex(point, color);
                mesh.colored_vertex(point + normal, Color32::TRANSPARENT);
                if previous.is_some() {
                    for i in [row, row + 1] {
                        mesh.add_triangle(i - 3, i - 2, i);
                        mesh.add_triangle(i, i - 2, i + 1);
                    }
                }
                previous = Some(t);
            }
        }
    }
}

fn clipped_stops(
    stops: &[(f64, Color32)],
    [lo, hi]: [f64; 2],
) -> impl Iterator<Item = (f64, Color32)> + '_ {
    // Cutting a strip must preserve the original fade on both sides of the gap.
    let sample = |t| {
        let index = stops.partition_point(|(p, _)| *p < t);
        let (end, b) = stops[index];
        if end == t {
            return (t, b);
        }
        let (start, a) = stops[index - 1];
        (t, a.lerp_to_gamma(b, ((t - start) / (end - start)) as f32))
    };
    std::iter::once(sample(lo))
        .chain(
            stops
                .iter()
                .copied()
                .filter(move |(t, _)| lo < *t && *t < hi),
        )
        .chain([sample(hi)])
}

fn position([start, end]: [f64; 2], value: f64) -> f64 {
    if start == end {
        0.0
    } else {
        ((value - start) / (end - start)).clamp(0.0, 1.0)
    }
}

fn interpolate([start, end]: [f64; 2], t: f64) -> f64 {
    start + (end - start) * t
}

fn smoothstep(low: f64, high: f64, value: f64) -> f64 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn clip_line(origin: DVec4, direction: DVec4, max_depth: f64) -> Option<[DVec4; 2]> {
    let mut start = f64::NEG_INFINITY;
    let mut end = f64::INFINITY;
    let distances = clip_planes(origin)
        .into_iter()
        .zip(clip_planes(direction))
        .chain([
            (origin.w - 1e-9, direction.w),
            (max_depth - origin.w, -direction.w),
        ]);
    for (offset, slope) in distances {
        if slope > 0.0 {
            start = start.max(-offset / slope);
        } else if slope < 0.0 {
            end = end.min(-offset / slope);
        } else if offset < 0.0 {
            return None;
        }
    }
    if start >= end || !start.is_finite() || !end.is_finite() {
        return None;
    }
    let segment = [start, end].map(|t| origin + direction * t);
    segment
        .iter()
        .all(|p| p.is_finite() && p.w > 0.0)
        .then_some(segment)
}
