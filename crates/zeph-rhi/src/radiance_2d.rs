use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};

use crate::Extent;

pub const COMPUTE_SHADER: &str = include_str!("../shaders/lighting/radiance_cascades_2d.wgsl");
pub const SPRITE_SHADER: &str = concat!(
    include_str!("../shaders/composition/glyph_outline.wgsl"),
    include_str!("../shaders/composition/sprite_outline.wgsl"),
    include_str!("../shaders/geometry/texture.wgsl"),
    include_str!("../shaders/lighting/radiance_sprite_2d.wgsl")
);

pub const MAX_AXIS: u32 = 128;
pub const MAX_BLOCKS: usize = 64;
const BASE_DIRECTIONS: u32 = 32;
const BOUNDARIES: [f32; 5] = [0.0, 0.25, 0.5, 1.0, 2.0];
const MAX_RADIANCE: f32 = f32::MAX / 128.0;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Block {
    pub bounds: [f32; 4],
    pub radiance: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct Lighting<'a> {
    pub probe_extent: Extent,
    pub canvas_view: Extent,
    pub canvas_size: [f32; 2],
    pub ambient: [f32; 3],
    pub blocks: &'a [Block],
}

impl Lighting<'_> {
    pub fn validate(self) -> Result<()> {
        let extent = self.probe_extent;
        ensure!(
            self.canvas_view.has_area(),
            "2D radiance cascades need a nonempty canvas view"
        );
        ensure!(
            extent.has_area() && extent.width <= MAX_AXIS && extent.height <= MAX_AXIS,
            "2D radiance cascade resolution must be between 1 and {MAX_AXIS} on each axis"
        );
        let [width, height] = self.canvas_size;
        let aspect = width / height;
        ensure!(
            width.is_finite()
                && width > 0.0
                && height.is_finite()
                && height > 0.0
                && aspect.is_finite()
                && aspect > 0.0
                && (extent.width as f32 / aspect).is_finite(),
            "2D radiance cascade canvas is out of range"
        );
        ensure!(
            self.ambient.into_iter().all(valid_radiance),
            "2D radiance cascade ambient color is out of range"
        );
        ensure!(
            self.blocks.len() <= MAX_BLOCKS,
            "2D radiance cascades support at most {MAX_BLOCKS} blocks"
        );
        for block in self.blocks {
            ensure!(
                self.block_has_area(*block),
                "2D radiance cascade block must have a finite, positive area"
            );
            ensure!(
                block.radiance.into_iter().all(valid_radiance),
                "2D radiance cascade block color is out of range"
            );
        }
        Ok(())
    }

    pub fn block_has_area(self, block: Block) -> bool {
        let [x0, y0, x1, y1] = self.grid_bounds(block.bounds);
        [x0, y0, x1, y1].into_iter().all(f32::is_finite) && x0 < x1 && y0 < y1
    }

    fn grid_bounds(self, bounds: [f32; 4]) -> [f32; 4] {
        let axes = [self.probe_extent.width, self.probe_extent.height];
        std::array::from_fn(|i| {
            let axis = i % 2;
            (f64::from(bounds[i]) * f64::from(axes[axis]) / f64::from(self.canvas_size[axis]))
                as f32
        })
    }
}

fn valid_radiance(value: f32) -> bool {
    (0.0..=MAX_RADIANCE).contains(&value)
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct ComputeUniforms {
    pub image: [u32; 4],
    pub level: [u32; 4],
    pub parent: [u32; 4],
    pub world_range: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SpriteUniforms {
    pub grid: [u32; 4],
    pub canvas_uv: [f32; 4],
    pub ambient: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct Pass {
    pub parameters: ComputeUniforms,
    pub workgroups: u32,
    pub parent: usize,
    pub destination: usize,
}

pub struct Plan {
    pub blocks: Vec<Block>,
    pub passes: [Pass; 5],
    pub scratch_bytes: [u64; 2],
    pub output_bytes: u64,
    pub sprite: SpriteUniforms,
}

impl Plan {
    pub fn new(lighting: Lighting<'_>, target: Extent) -> Result<Self> {
        lighting.validate()?;
        ensure!(
            target.has_area(),
            "2D radiance cascades need a nonempty target"
        );
        let dimensions = [lighting.probe_extent.width, lighting.probe_extent.height];
        let [w, h] = dimensions;
        let [width, height] = lighting.canvas_size;
        let aspect = width / height;
        let image = [w, h, lighting.blocks.len() as u32, 0];
        let levels: [[u32; 4]; 4] = std::array::from_fn(|level| {
            let stride = 1 << level;
            [
                w.div_ceil(stride),
                h.div_ceil(stride),
                BASE_DIRECTIONS * stride,
                stride,
            ]
        });
        let counts = levels.map(|[cols, rows, rays, _]| cols * rows * rays);
        let passes = std::array::from_fn(|index| {
            let resolve = index == 4;
            let level = 3usize.saturating_sub(index);
            let parameters = ComputeUniforms {
                image,
                level: levels[level],
                parent: if resolve {
                    levels[0]
                } else {
                    levels.get(level + 1).copied().unwrap_or([0; 4])
                },
                world_range: [aspect, 1.0, BOUNDARIES[level], BOUNDARIES[level + 1]],
            };
            let threads = if resolve { w * h } else { counts[level] };
            Pass {
                parameters,
                workgroups: threads.div_ceil(64),
                parent: if resolve { 0 } else { (level + 1) % 2 },
                destination: if resolve { 2 } else { level % 2 },
            }
        });
        let mut blocks: Vec<_> = lighting
            .blocks
            .iter()
            .map(|block| Block {
                bounds: lighting.grid_bounds(block.bounds),
                radiance: block.radiance,
            })
            .collect();
        if blocks.is_empty() {
            blocks.push(Block::default());
        }
        let [target_width, target_height] = [f64::from(target.width), f64::from(target.height)];
        let [view_width, view_height] = [
            f64::from(lighting.canvas_view.width),
            f64::from(lighting.canvas_view.height),
        ];
        let scale = (view_width / f64::from(width)).min(view_height / f64::from(height));
        let x = view_width / (target_width * scale * f64::from(width));
        let y = view_height / (target_height * scale * f64::from(height));
        let canvas_uv = [
            x as f32,
            y as f32,
            (0.5 - 0.5 * target_width * x) as f32,
            (0.5 - 0.5 * target_height * y) as f32,
        ];
        ensure!(
            canvas_uv.into_iter().all(f32::is_finite),
            "2D radiance cascade projection is out of range"
        );
        let [r, g, b] = lighting.ambient;
        Ok(Self {
            blocks,
            passes,
            scratch_bytes: [counts[0].max(counts[2]), counts[1].max(counts[3])]
                .map(|n| 16 * u64::from(n)),
            output_bytes: 16 * u64::from(w * h),
            sprite: SpriteUniforms {
                grid: [w, h, 0, 0],
                canvas_uv,
                ambient: [r, g, b, 0.0],
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radiance_plan_matches_fixed_probe_allocations_and_letterboxing() -> Result<()> {
        for (width, height, total) in [(64, 40, 2_007_040), (96, 60, 4_515_840)] {
            let plan = Plan::new(
                Lighting {
                    probe_extent: Extent { width, height },
                    canvas_view: Extent {
                        width: 160,
                        height: 160,
                    },
                    canvas_size: [1.6, 1.0],
                    ambient: [0.05; 3],
                    blocks: &[],
                },
                Extent {
                    width: 160,
                    height: 160,
                },
            )?;
            assert_eq!(
                plan.scratch_bytes.iter().sum::<u64>() + plan.output_bytes,
                total
            );
            assert_eq!(plan.passes.map(|pass| pass.destination), [1, 0, 1, 0, 2]);
            assert_eq!(plan.passes.map(|pass| pass.parent), [0, 1, 0, 1, 0]);
            assert_eq!(plan.blocks.len(), 1);
            assert!(plan.passes.iter().all(|pass| pass.parameters.image[2] == 0));
            let [sx, sy, bx, by] = plan.sprite.canvas_uv;
            assert!((sx * 160.0 + bx - 1.0).abs() < 1e-6);
            assert!((sy * 30.0 + by).abs() < 1e-6);
            assert!((sy * 130.0 + by - 1.0).abs() < 1e-6);
        }
        Ok(())
    }
}
