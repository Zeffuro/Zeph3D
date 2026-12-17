use crate::{LightingUniforms, cascade_tile_size};

use super::{Matrix, VisibilityView};

pub(super) const MAX_RECEIVER_PLANES: usize = 6 + 12;
type Vec3 = [f64; 3];
type Plane = [f64; 4];

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Receiver {
    planes: [[f32; 4]; MAX_RECEIVER_PLANES],
    count: usize,
}

impl Receiver {
    pub(super) fn build(
        uniforms: &LightingUniforms,
        camera: VisibilityView,
        light: &Matrix,
        tile: usize,
    ) -> Option<Self> {
        if tile >= 2 || uniforms.settings[2] != 0.0 || uniforms.eye[3] != 0.0 {
            return None;
        }
        let planes = slice_planes(uniforms, camera.clip_from_world(), tile)?;
        let corners = slice_corners(&planes, uniforms.view_depth.map(f64::from))?;
        let ([x, y, z], padding) = atlas_padding(light, uniforms.sun)?;
        let toward_light = unit(z)?;
        let mut receiver = Self {
            planes: [[0.0; 4]; MAX_RECEIVER_PLANES],
            count: 0,
        };
        let mut add = |inward: Vec3| -> Option<()> {
            let normal = inward.map(|v| v as f32);
            let inward = normal.map(f64::from);
            if dot(inward, toward_light) < 0.0
                || receiver
                    .planes()
                    .iter()
                    .any(|old| dot(xyz(old.map(f64::from)), inward) >= 1.0 - 1.0e-7)
            {
                return Some(());
            }
            let lower = corners
                .iter()
                .map(|&point| dot(point, inward))
                .fold(f64::INFINITY, f64::min);
            let pad = padding
                .into_iter()
                .zip([x, y, z])
                .map(|(distance, axis)| distance * dot(inward, axis).abs())
                .sum::<f64>();
            let plane = [
                normal[0],
                normal[1],
                normal[2],
                (pad * 1.01 + 1.0e-4 - lower) as f32,
            ];
            if !plane.iter().all(|value| value.is_finite()) {
                return None;
            }
            *receiver.planes.get_mut(receiver.count)? = plane;
            receiver.count += 1;
            Some(())
        };
        // Keep slice faces that contain a ray toward the light, then close the sides
        // with supporting planes through the slice edges parallel to that ray.
        for plane in planes {
            let inward = unit(xyz(plane))?;
            if dot(inward, toward_light) > 1.0e-7 {
                add(inward)?;
            }
        }
        for (start, end) in [
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 0),
            (4, 5),
            (5, 6),
            (6, 7),
            (7, 4),
            (0, 4),
            (1, 5),
            (2, 6),
            (3, 7),
        ] {
            let Some(inward) = unit(cross(sub(corners[end], corners[start]), toward_light)) else {
                continue;
            };
            let offset = dot(corners[start], inward);
            let (low, high) = corners
                .iter()
                .map(|&point| dot(point, inward) - offset)
                .fold((0.0_f64, 0.0_f64), |(l, h), v| (l.min(v), h.max(v)));
            if low < -1e-6 && high > 1e-6 {
                continue;
            }
            let sign = if low < -1e-6 { -1.0 } else { 1.0 };
            // Tilt by the float quantization margin so the plane contains the whole ray.
            add(std::array::from_fn(|i| {
                sign * inward[i] + 2.0e-7 * toward_light[i]
            }))?;
        }
        (receiver.count > 0).then_some(receiver)
    }

    pub(super) fn planes(&self) -> &[[f32; 4]] {
        &self.planes[..self.count]
    }
}

fn slice_planes(uniforms: &LightingUniforms, clip: &Matrix, tile: usize) -> Option<[Plane; 6]> {
    let base = &uniforms.camera_matrix;
    let depth = uniforms.view_depth;
    if base.map(|column| column[3]) != depth
        || !clip.iter().flatten().all(|value| value.is_finite())
        || clip.iter().zip(base).any(|(a, b)| a[2..] != b[2..])
    {
        return None;
    }
    let depth = depth.map(f64::from);
    let forward = xyz(depth);
    let forward_len2 = dot(forward, forward);
    if !(0.999..=1.001).contains(&forward_len2) {
        return None;
    }
    let z_clip = base.map(|column| f64::from(column[2]));
    let z_scale = dot(xyz(z_clip), forward) / forward_len2;
    let near_depth = (z_clip[3] - z_scale * depth[3]) / (1.0 - z_scale);
    if z_scale > 0.0
        || !(0.05..=0.15).contains(&near_depth)
        || (0..3).any(|i| (z_clip[i] - z_scale * forward[i]).abs() > 1.0e-6 * z_scale.abs())
    {
        return None;
    }
    // The visibility camera may widen the horizontal and vertical clip rows for jitter.
    for row in 0..2 {
        let column = (0..4).max_by(|a, b| base[*a][row].abs().total_cmp(&base[*b][row].abs()))?;
        let scale = clip[column][row] / base[column][row];
        if !(0.49..=1.0).contains(&scale)
            || clip.iter().zip(base).any(|(a, b)| {
                let expected = scale * b[row];
                (a[row] - expected).abs() > 4.0 * f32::EPSILON * expected.abs()
            })
        {
            return None;
        }
    }
    let [blend_start, blend_end, fade, shadow_end] = uniforms.shadow_cascades.depth.map(f64::from);
    if !(near_depth <= blend_start
        && blend_start < blend_end
        && blend_end <= fade
        && fade < shadow_end
        && shadow_end <= 128.0)
    {
        return None;
    }
    let [x, y, z, offset] = depth;
    let (start, end) = if tile == 0 {
        // Reverse Z puts the near plane at w - z for both finite and infinite lenses.
        // Ignoring the camera far plane only enlarges the slice.
        (std::array::from_fn(|i| depth[i] - z_clip[i]), blend_end)
    } else {
        ([x, y, z, offset - blend_start], shadow_end)
    };
    let side =
        |row: usize, sign: f64| std::array::from_fn(|i| depth[i] + sign * f64::from(clip[i][row]));
    Some([
        side(0, 1.0),
        side(0, -1.0),
        side(1, 1.0),
        side(1, -1.0),
        start,
        [-x, -y, -z, end - offset],
    ])
}

fn slice_corners(planes: &[Plane; 6], depth: Plane) -> Option<[Vec3; 8]> {
    let mut corners = [[0.0; 3]; 8];
    for (i, end) in [planes[4], planes[5]].into_iter().enumerate() {
        let opposite = planes[5 - i];
        for (j, (x, y)) in [(0, 2), (0, 3), (1, 3), (1, 2)].into_iter().enumerate() {
            let point = intersect(planes[x], planes[y], end)?;
            // Oblique projections can reverse which cap bounds a corner ray.
            if dot(xyz(depth), point) + depth[3] <= 0.0
                || dot(xyz(opposite), point) + opposite[3] <= 0.0
            {
                return None;
            }
            corners[i * 4 + j] = point;
        }
    }
    Some(corners)
}

fn atlas_padding(light: &Matrix, sun: [f32; 4]) -> Option<([Vec3; 3], Vec3)> {
    if light.map(|c| c[3]) != [0.0, 0.0, 0.0, 1.0] {
        return None;
    }
    let [a, b, c] = [0, 1, 2].map(|row| std::array::from_fn(|col| f64::from(light[col][row])));
    let [x, y, z] = [unit(a)?, unit(b)?, unit(c)?];
    let sun = unit(xyz(sun.map(f64::from)))?;
    let det = dot(x, cross(y, z));
    if dot(z, sun) < 0.999999 || dot(x, y).abs().max(dot(x, z).abs()).max(dot(y, z).abs()) > 1.0e-5
    {
        return None;
    }
    // Two texels cover the outer PCF tap and raster sample position. The shader
    // clamps the normal/sun denominator to 0.15 for the receiver depth gradient.
    let dx = 4.0 / (f64::from(cascade_tile_size()) * length(a));
    let dy = 4.0 / (f64::from(cascade_tile_size()) * length(b));
    let dz = dx.hypot(dy) / 0.15;
    if !(0.0..=16.0).contains(&dz) {
        return None;
    }
    // The reciprocal axes map texel offsets back to world space even after rounding.
    let axes = [cross(y, z), cross(z, x), cross(x, y)].map(|v| v.map(|value| value / det));
    Some((axes, [dx, dy, dz]))
}

fn xyz([x, y, z, _]: Plane) -> Vec3 {
    [x, y, z]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}

fn cross([a, b, c]: Vec3, [x, y, z]: Vec3) -> Vec3 {
    [b * z - c * y, c * x - a * z, a * y - b * x]
}

fn length(v: Vec3) -> f64 {
    dot(v, v).sqrt()
}

fn unit(v: Vec3) -> Option<Vec3> {
    let len = length(v);
    (len.is_finite() && len > 1e-12).then(|| v.map(|value| value / len))
}

fn intersect(a: Plane, b: Plane, c: Plane) -> Option<Vec3> {
    let (bc, ca, ab) = (
        cross(xyz(b), xyz(c)),
        cross(xyz(c), xyz(a)),
        cross(xyz(a), xyz(b)),
    );
    let determinant = dot(xyz(a), bc);
    if !determinant.is_finite() || determinant.abs() < 1e-12 {
        return None;
    }
    let point =
        std::array::from_fn(|i| -(a[3] * bc[i] + b[3] * ca[i] + c[3] * ab[i]) / determinant);
    point.iter().all(|value| value.is_finite()).then_some(point)
}
