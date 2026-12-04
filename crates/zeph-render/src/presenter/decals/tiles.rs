use glam::{DVec2, DVec3, DVec4, Mat4};
use zeph_rhi::{Extent, MAX_DECAL_TILES, MaterialDecalTiles};

const PIXEL_MARGIN: f64 = 2.0;
const FLOAT_DOT_ERROR: f64 = 8.0 * f32::EPSILON as f64;

enum Bounds {
    Full,
    Outside,
    Rect([u32; 4]),
}

pub(super) fn bin(
    tiles: &mut MaterialDecalTiles,
    extent: Extent,
    clip: Mat4,
    transforms: impl IntoIterator<Item = Mat4>,
) -> [u32; 3] {
    if !extent.has_area() {
        return [0; 3];
    }
    let mut shift = 5;
    let (columns, rows) = loop {
        let columns = extent.width.div_ceil(1 << shift);
        let rows = extent.height.div_ceil(1 << shift);
        if u64::from(columns) * u64::from(rows) <= MAX_DECAL_TILES as u64 {
            break (columns, rows);
        }
        shift += 1;
    };
    tiles.masks[..(columns * rows).div_ceil(8) as usize].fill([0; 4]);
    let size = DVec2::new(f64::from(extent.width), f64::from(extent.height));
    for (index, local) in transforms.into_iter().enumerate() {
        let [left, top, right, bottom] = match projected_bounds(local, clip, size) {
            Bounds::Full => [0, 0, extent.width - 1, extent.height - 1],
            Bounds::Outside => continue,
            Bounds::Rect(rect) => rect,
        };
        for row in (top >> shift)..=(bottom >> shift) {
            for col in (left >> shift)..=(right >> shift) {
                let tile = (row * columns + col) as usize;
                let bit = 1 << (index + (tile & 1) * 16);
                tiles.masks[tile >> 3][(tile >> 1) & 3] |= bit;
            }
        }
    }
    [shift, columns, rows]
}

fn projected_bounds(local: Mat4, clip: Mat4, size: DVec2) -> Bounds {
    let local = local.as_dmat4();
    let world = local.inverse();
    if !world.is_finite() {
        return Bounds::Full;
    }
    let clips = clip.as_dmat4();
    let max_world =
        world.x_axis.abs() + world.y_axis.abs() + world.z_axis.abs() + world.w_axis.abs();
    let local_error = (local.x_axis.abs() * max_world.x
        + local.y_axis.abs() * max_world.y
        + local.z_axis.abs() * max_world.z
        + local.w_axis.abs())
        * FLOAT_DOT_ERROR;
    if local_error.truncate().max_element() > 0.01 {
        return Bounds::Full;
    }
    let half = DVec3::ONE + local_error.truncate() * 2.0;
    let max_world = world.x_axis.abs() * half.x
        + world.y_axis.abs() * half.y
        + world.z_axis.abs() * half.z
        + world.w_axis.abs();
    let clip_error = (clips.x_axis.abs() * max_world.x
        + clips.y_axis.abs() * max_world.y
        + clips.z_axis.abs() * max_world.z
        + clips.w_axis.abs())
        * FLOAT_DOT_ERROR;
    let project = clips * world;
    let mut low = DVec2::splat(f64::INFINITY);
    let mut high = DVec2::splat(f64::NEG_INFINITY);
    for corner in 0..8 {
        let signed = |axis, span: f64| {
            if corner & (1 << axis) == 0 {
                -span
            } else {
                span
            }
        };
        let point =
            project * DVec4::new(signed(0, half.x), signed(1, half.y), signed(2, half.z), 1.0);
        // The entire volume is safe to project only while every corner is in front of the camera.
        if !point.is_finite() || point.w <= clip_error.w + f64::EPSILON {
            return Bounds::Full;
        }
        let ratio = DVec2::new(point.x, -point.y) / point.w;
        let error = (DVec2::new(clip_error.x, clip_error.y) + ratio.abs() * clip_error.w)
            / (point.w - clip_error.w);
        low = low.min(ratio - error);
        high = high.max(ratio + error);
    }
    let bounds = |ndc: DVec2, margin: f64| {
        ((ndc * 0.5 + DVec2::splat(0.5)) * size + DVec2::splat(margin))
            .floor()
            .to_array()
    };
    let [left, top] = bounds(low, -PIXEL_MARGIN);
    let [right, bottom] = bounds(high, PIXEL_MARGIN);
    if right < 0.0 || bottom < 0.0 || left >= size.x || top >= size.y {
        return Bounds::Outside;
    }
    Bounds::Rect([
        left.max(0.0) as u32,
        top.max(0.0) as u32,
        right.min(size.x - 1.0) as u32,
        bottom.min(size.y - 1.0) as u32,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    fn mask(tiles: &MaterialDecalTiles, tile: usize) -> u32 {
        (tiles.masks[tile >> 3][(tile >> 1) & 3] >> ((tile & 1) * 16)) & 0xffff
    }

    #[test]
    fn material_decal_tiles_preserve_projector_order_and_camera_inside_coverage() {
        let extent = Extent {
            width: 128,
            height: 128,
        };
        let mut tiles = MaterialDecalTiles::default();
        let translated = |position| {
            Mat4::from_scale_rotation_translation(Vec3::splat(0.1), glam::Quat::IDENTITY, position)
                .inverse()
        };
        let mut transforms = [translated(Vec3::splat(5.0)); 12];
        transforms[0] = translated(Vec3::new(-0.25, 0.25, 0.5));
        transforms[11] = transforms[0];
        assert_eq!(
            bin(&mut tiles, extent, Mat4::IDENTITY, transforms),
            [5, 4, 4]
        );
        assert_eq!(mask(&tiles, 5), (1 << 11) | 1);
        assert_eq!(mask(&tiles, 9), 0);

        assert_eq!(
            bin(
                &mut tiles,
                extent,
                Mat4::perspective_infinite_reverse_rh(0.8, 1.0, 0.05),
                [Mat4::IDENTITY]
            ),
            [5, 4, 4]
        );
        assert!((0..16).all(|tile| mask(&tiles, tile) == 1));
        let extent = Extent {
            width: 7680,
            height: 4320,
        };
        assert_eq!(
            bin(&mut tiles, extent, Mat4::IDENTITY, [Mat4::IDENTITY]),
            [6, 120, 68]
        );
        assert_eq!(mask(&tiles, 8159), 1);
    }
}
