use crate::Extent;

use super::{LightingUniforms, MAX_LOCAL_LIGHTS};

impl LightingUniforms {
    /// Compact only the final upload copy. Shadow matrices and face offsets stay in atlas order.
    pub fn cull_lights_for_upload(&mut self, extent: Extent) {
        let count = self.local_light_count[0] as usize;
        // Ray visibility bits use the original light indices.
        if count == 0
            || count > MAX_LOCAL_LIGHTS
            || self.local_shadows.counts[3] != 0
            || !extent.has_area()
        {
            return;
        }

        let planes = camera_planes(self.camera_matrix, extent);
        let mut kept = 0;
        for i in 0..count {
            let sphere = self.local_lights[i].position_range;
            if outside_view(&planes, sphere) {
                continue;
            }
            if kept != i {
                self.local_lights[kept] = self.local_lights[i];
            }
            kept += 1;
        }
        self.local_light_count[0] = kept as u32;
    }
}

struct Plane {
    equation: [f64; 4],
    length: f64,
    error: [f64; 4],
}

impl Plane {
    fn new(a: [f64; 4], b: [f64; 4]) -> Self {
        let equation = std::array::from_fn(|i| a[i] + b[i]);
        let [x, y, z, _] = equation;
        // The shader rounds each clip coordinate before hardware clipping.
        let error =
            std::array::from_fn(|i| (a[i].abs() + b[i].abs()) * (16.0 * f64::from(f32::EPSILON)));
        Self {
            equation,
            length: (x * x + y * y + z * z).sqrt(),
            error,
        }
    }
}

// MSAA interpolates at the pixel center, which can extrapolate past depth clipping
// or even across w = 0. Keep both signs of w and reject only on the side planes.
fn outside_view(planes: &[Plane; 4], sphere: [f32; 4]) -> bool {
    let [x, y, z, r] = sphere.map(f64::from);
    let mut outside_positive = false;
    let mut outside_negative = false;
    for plane in planes {
        let [a, b, c, d] = plane.equation;
        let [ex, ey, ez, ew] = plane.error;
        let slack = ex * (x.abs() + r) + ey * (y.abs() + r) + ez * (z.abs() + r) + ew;
        let distance = a * x + b * y + c * z + d;
        let reach = r * plane.length + slack;
        outside_positive |= distance < -reach;
        outside_negative |= distance > reach;
    }
    outside_positive && outside_negative
}

fn camera_planes(matrix: [[f32; 4]; 4], extent: Extent) -> [Plane; 4] {
    let [x, y, _, w] = std::array::from_fn(|i| matrix.map(|column| f64::from(column[i])));
    // Allow two pixels at the sides for multisampled edges and subpixel rasterization.
    let expand = |size| w.map(|n| n * (1.0 + 4.0 / f64::from(size)));
    let horizontal = expand(extent.width);
    let vertical = expand(extent.height);
    [
        Plane::new(horizontal, x),
        Plane::new(horizontal, x.map(|n| -n)),
        Plane::new(vertical, y),
        Plane::new(vertical, y.map(|n| -n)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytemuck::Zeroable;

    const SIZE: Extent = Extent {
        width: 1920,
        height: 1080,
    };
    const IDENTITY: [[f32; 4]; 4] = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];

    fn lights(matrix: [[f32; 4]; 4], spheres: &[[f32; 4]]) -> LightingUniforms {
        let mut u = LightingUniforms::zeroed();
        u.camera_matrix = matrix;
        u.local_light_count[0] = spheres.len() as u32;
        for (i, &sphere) in spheres.iter().enumerate() {
            let light = &mut u.local_lights[i];
            light.position_range = sphere;
            light.color_intensity = [1., 0., 0., i as f32 + 1.];
        }
        u
    }

    #[test]
    fn upload_compaction_preserves_order_face_addresses_and_source() {
        let mut u = lights(
            IDENTITY,
            &[
                [-2., 0., 0.5, 0.2],
                [0., 0., 0.5, 0.1],
                [2., 0., 0.5, 0.5],
                [0., -2., 0.5, 0.2],
                [0., 2., 0.5, 0.2],
                [0., -2., -0.5, 0.2],
                [0., 2., 1.5, 0.2],
                [1.25, 0., 0.5, 0.25],
            ],
        );
        for (i, light) in u.local_lights.iter_mut().enumerate() {
            light.direction_inner_cos = [0., 0., -1., 0.9];
            light.cone = [0.8, 1., i as f32 + 1., 0.];
            u.local_shadows.matrices[i][0][0] = i as f32;
        }
        u.local_shadows.counts[0] = 8;
        let mut upload = u;
        upload.cull_lights_for_upload(SIZE);
        assert_eq!(upload.local_light_count, [2, 0, 0, 0]);
        for (i, j) in [(0, 1), (1, 7)] {
            assert_eq!(
                bytemuck::bytes_of(&upload.local_lights[i]),
                bytemuck::bytes_of(&u.local_lights[j])
            );
        }
        assert_eq!(
            bytemuck::bytes_of(&upload.local_shadows),
            bytemuck::bytes_of(&u.local_shadows)
        );
        assert_eq!(u.local_light_count[0], 8);
        let mut next = u;
        next.camera_matrix[3][0] = 2.;
        next.cull_lights_for_upload(SIZE);
        assert_eq!(next.local_light_count[0], 1);
        assert_eq!(next.local_lights[0].cone[2], 1.);
    }

    #[test]
    fn multisampled_centers_keep_extrapolated_depth_and_negative_w() {
        let mut u = lights(
            [
                [2., 0., 0., 0.],
                [0., 1., 0., 0.],
                [0.125, -0.25, 0., 1.],
                [0., 0., 0.125, 0.],
            ],
            &[
                [0., 0., -2., 0.25],
                [0., 0., 0., 0.3],
                [0., 0., 9999., 0.1],
                [0.99, 0., 2., 0.13],
                [1.1, 0., 2., 0.13],
                [0., 0., 0.01, 0.02],
            ],
        );
        u.cull_lights_for_upload(SIZE);
        assert_eq!(u.local_light_count[0], 5);
        assert_eq!(
            u.local_lights[..5]
                .iter()
                .map(|l| l.color_intensity[3])
                .collect::<Vec<_>>(),
            [1., 2., 3., 4., 6.]
        );
    }

    #[test]
    fn camera_light_bounds_allow_sample_margin_and_large_world_cancellation() {
        let mut u = lights(IDENTITY, &[[1.015, 0., 0.5, 0.01]]);
        let mut small = u;
        small.cull_lights_for_upload(Extent {
            width: 128,
            height: 72,
        });
        assert_eq!(small.local_light_count[0], 1);
        u.cull_lights_for_upload(SIZE);
        assert_eq!(u.local_light_count[0], 0);
        let mut m = IDENTITY;
        m[3][0] = -9990.;
        let mut far = lights(m, &[[9991.02, 0., 0.5, 0.01], [9991.2, 0., 0.5, 0.01]]);
        far.cull_lights_for_upload(SIZE);
        assert_eq!(far.local_light_count[0], 1);
        assert_eq!(far.local_lights[0].position_range[0], 9991.02);
    }

    #[test]
    fn ray_indices_and_empty_viewports_bypass_camera_light_compaction() {
        let mut u = lights(IDENTITY, &[[5., 0., 0., 1.], [0., 0., 0.5, 0.1]]);
        for (flag, extent) in [(1, SIZE), (0, Extent::default())] {
            u.local_shadows.counts[3] = flag;
            let original = u;
            u.cull_lights_for_upload(extent);
            assert_eq!(bytemuck::bytes_of(&original), bytemuck::bytes_of(&u));
        }
    }
}
