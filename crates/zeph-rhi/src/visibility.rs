use anyhow::{Context, Result, ensure};
use bytemuck::{Pod, Zeroable};

use crate::{Draw, Frame, MAX_VERTICES, Vertex};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct VisibilityInstance {
    pub center_half_size: [f32; 4],
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct VisibilityView {
    clip: [[f32; 4]; 4],
    planes: [[f32; 4]; 6],
}

impl VisibilityView {
    pub fn new(clip_from_world: [[f32; 4]; 4]) -> Result<Self> {
        let [x, y, z, w] = std::array::from_fn(|row| clip_from_world.map(|column| column[row]));
        let side = |row: [f32; 4], sign| std::array::from_fn(|i| w[i] + row[i] * sign);
        // The clip depth interval is [0, w] in both reverse-Z and forward-Z.
        let planes = [
            side(x, 1.),
            side(x, -1.),
            side(y, 1.),
            side(y, -1.),
            z,
            side(z, -1.),
        ];
        let view = Self {
            clip: clip_from_world,
            planes,
        };
        view.validate()?;
        Ok(view)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.clip
                .iter()
                .chain(&self.planes)
                .flatten()
                .all(|value| value.is_finite()),
            "nonfinite visibility transform"
        );
        Ok(())
    }

    pub fn contains(&self, instance: &VisibilityInstance) -> bool {
        let [x, y, z, half_size] = instance.center_half_size;
        self.planes.iter().all(|&[a, b, c, d]| {
            let distance = a * x + b * y + c * z + d;
            let reach = half_size * (a.abs() + b.abs() + c.abs());
            distance + reach >= 0.0
        })
    }

    pub fn select(&self, instances: &[VisibilityInstance], visible: &mut Vec<u32>) {
        visible.clear();
        visible.extend(
            instances
                .iter()
                .enumerate()
                .filter_map(|(id, instance)| self.contains(instance).then_some(id as u32)),
        );
    }

    fn transform(&self, [x, y, z]: [f32; 3]) -> [f32; 4] {
        let [a, b, c, d] = self.clip;
        std::array::from_fn(|i| a[i] * x + b[i] * y + c[i] * z + d[i])
    }
}

#[derive(Clone, Copy)]
pub struct VisibilityFrame<'a> {
    pub view: VisibilityView,
    pub instances: &'a [VisibilityInstance],
}

impl VisibilityFrame<'_> {
    pub fn validate(&self) -> Result<()> {
        self.validate_capacity(MAX_VERTICES / VISIBILITY_INDICES.len())
    }

    pub fn validate_capacity(&self, capacity: usize) -> Result<()> {
        ensure!(
            self.instances.len() <= capacity,
            "visibility instances exceed the limit of {capacity}"
        );
        self.view.validate()?;
        for instance in self.instances {
            let [x, y, z, half_size] = instance.center_half_size;
            ensure!(
                [x, y, z, half_size].iter().all(|value| value.is_finite()) && half_size > 0.0,
                "invalid visibility bounds"
            );
            ensure!(
                instance
                    .color
                    .iter()
                    .all(|value| (0.0..=1.0).contains(value)),
                "invalid visibility color"
            );
        }
        Ok(())
    }

    pub(super) fn with_cpu_draw<T>(
        self,
        clear: [f32; 4],
        draw: impl FnOnce(Frame<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut vertices = Vec::new();
        vertices
            .try_reserve_exact(self.instances.len() * VISIBILITY_INDICES.len())
            .context("allocate CPU visibility vertices")?;
        for instance in self
            .instances
            .iter()
            .filter(|instance| self.view.contains(instance))
        {
            let [x, y, z, half_size] = instance.center_half_size;
            for index in VISIBILITY_INDICES {
                let [vx, vy, vz, shade] = VISIBILITY_VERTICES[usize::from(index)];
                let [r, g, b, a] = instance.color;
                vertices.push(Vertex {
                    clip_position: self.view.transform([
                        x + vx * half_size,
                        y + vy * half_size,
                        z + vz * half_size,
                    ]),
                    color: [r * shade, g * shade, b * shade, a],
                    ..Default::default()
                });
            }
        }
        let draws = [Draw {
            first_vertex: 0,
            vertex_count: vertices.len() as u32,
            texture: None,
        }];
        draw(Frame {
            clear,
            vertices: &vertices,
            draws: if vertices.is_empty() { &[] } else { &draws },
            lighting: None,
            visibility: None,
        })
    }
}

pub const VISIBILITY_VERTICES: [[f32; 4]; 24] = [
    [-1., -1., 1., 0.86],
    [1., -1., 1., 0.86],
    [1., 1., 1., 0.86],
    [-1., 1., 1., 0.86],
    [1., -1., -1., 0.65],
    [-1., -1., -1., 0.65],
    [-1., 1., -1., 0.65],
    [1., 1., -1., 0.65],
    [-1., -1., -1., 0.72],
    [-1., -1., 1., 0.72],
    [-1., 1., 1., 0.72],
    [-1., 1., -1., 0.72],
    [1., -1., 1., 0.55],
    [1., -1., -1., 0.55],
    [1., 1., -1., 0.55],
    [1., 1., 1., 0.55],
    [-1., 1., 1., 1.00],
    [1., 1., 1., 1.00],
    [1., 1., -1., 1.00],
    [-1., 1., -1., 1.00],
    [-1., -1., -1., 0.46],
    [1., -1., -1., 0.46],
    [1., -1., 1., 0.46],
    [-1., -1., 1., 0.46],
];

pub const VISIBILITY_INDICES: [u16; 36] = [
    0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7, 8, 9, 10, 8, 10, 11, 12, 13, 14, 12, 14, 15, 16, 17, 18,
    16, 18, 19, 20, 21, 22, 20, 22, 23,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_frustum_accepts_touching_bounds_and_rejects_all_six_outside_planes() -> Result<()> {
        let view = VisibilityView::new([
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [0., 0., 0., 1.],
        ])?;
        let instance = |center_half_size| VisibilityInstance {
            center_half_size,
            color: [1.; 4],
        };
        for outside in [
            [-1.25, 0., 0.5, 0.125],
            [1.25, 0., 0.5, 0.125],
            [0., -1.25, 0.5, 0.125],
            [0., 1.25, 0.5, 0.125],
            [0., 0., -0.25, 0.125],
            [0., 0., 1.25, 0.125],
        ] {
            assert!(!view.contains(&instance(outside)));
            let [x, y, z, _] = outside;
            assert!(view.contains(&instance([x, y, z, 0.25])));
        }
        let instances = [
            instance([0., 0., 0.5, 0.125]),
            instance([2., 0., 0.5, 0.125]),
        ];
        let batch = VisibilityFrame {
            view,
            instances: &instances,
        };
        batch.validate()?;
        batch.with_cpu_draw([0.; 4], |frame| {
            assert_eq!(frame.vertices.len(), VISIBILITY_INDICES.len());
            frame.validate()
        })?;
        Ok(())
    }
}
