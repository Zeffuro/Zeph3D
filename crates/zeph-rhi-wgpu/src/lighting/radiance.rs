use std::{ops::Range, sync::OnceLock};

use anyhow::Result;

use super::{AoShade, HDR_FORMAT, LIT_VERTEX_LAYOUT, Lighting, VERTEX_BUFFERS, pipeline};
use crate::{gpu_errors, render::radiance_3d::VERTEX_STRIDE};

pub(super) const RADIANCE_BUFFERS: [wgpu::VertexBufferLayout<'static>; 2] = [
    LIT_VERTEX_LAYOUT,
    wgpu::VertexBufferLayout {
        array_stride: VERTEX_STRIDE,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![5 => Float32x3],
    },
];

pub(super) type FlatShades<T> = [[OnceLock<T>; 3]; 2];

pub(super) struct FlatDraw {
    pub vertices: Range<u32>,
    pub ao: AoShade,
    pub radiance: bool,
    pub indexed_motion: bool,
}

impl FlatDraw {
    fn select<'a, T>(
        &self,
        cache: &'a FlatShades<T>,
        velocity: Option<&'a T>,
        create: impl FnOnce() -> Result<T>,
    ) -> Result<Option<&'a T>> {
        if self.vertices.is_empty() || self.indexed_motion {
            return Ok(None);
        }
        if !self.radiance && velocity.is_some() {
            return Ok(velocity);
        }
        let slot = &cache[usize::from(self.radiance)][self.ao.index()];
        if let Some(shade) = slot.get() {
            return Ok(Some(shade));
        }
        let shade = create()?;
        Ok(Some(slot.get_or_init(|| shade)))
    }
}

impl Lighting {
    pub(super) fn flat_shade<'a>(
        &'a self,
        device: &wgpu::Device,
        draw: FlatDraw,
        velocity: Option<&'a wgpu::RenderPipeline>,
    ) -> Result<Option<&'a wgpu::RenderPipeline>> {
        draw.select(&self.flat_shades, velocity, || {
            let ao = draw.ao;
            let surface = ao
                .enabled()
                .then(|| self.surface.as_deref().expect("prepared AO resources"));
            let fragment = match ao {
                AoShade::Off => "fs_lit",
                AoShade::Positions => "fs_lit_ao",
                AoShade::OpaqueDepth => "fs_lit_ao_depth",
            };
            let vertex = if draw.radiance {
                ("vs_lit_radiance", &RADIANCE_BUFFERS[..])
            } else {
                ("vs_lit", &VERTEX_BUFFERS[..])
            };
            let layouts = [
                Some(&self.scene_layout),
                Some(&self.shade_layout),
                surface.map(|surface| surface.shade_layout(ao)),
            ];
            let count = if draw.radiance || ao.enabled() { 3 } else { 2 };
            gpu_errors(device, "creating wgpu flat HDR shade pipeline", || {
                pipeline(
                    device,
                    &self.geometry,
                    &layouts[..count],
                    vertex,
                    Some((fragment, HDR_FORMAT)),
                    true,
                    self.samples,
                )
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_shade_skips_materials_terrain_and_motion_pipelines() {
        let cache = FlatShades::<u32>::default();
        let mut draw = FlatDraw {
            vertices: 0..0,
            ao: AoShade::OpaqueDepth,
            radiance: false,
            indexed_motion: false,
        };
        let unused = || -> Result<u32> { panic!("unexpected flat shade creation") };
        assert_eq!(draw.select(&cache, None, unused).unwrap(), None);
        draw.vertices = 6..6;
        draw.radiance = true;
        assert_eq!(draw.select(&cache, None, unused).unwrap(), None);
        draw.vertices = 6..9;
        draw.indexed_motion = true;
        assert_eq!(draw.select(&cache, None, unused).unwrap(), None);
        draw.indexed_motion = false;
        assert_eq!(draw.select(&cache, Some(&1), || Ok(2)).unwrap(), Some(&2));
        draw.radiance = false;
        assert_eq!(draw.select(&cache, Some(&1), unused).unwrap(), Some(&1));
        assert_eq!(draw.select(&cache, None, || Ok(3)).unwrap(), Some(&3));
    }

    #[test]
    fn flat_shade_retries_failed_creation_and_reuses_each_ao_and_radiance_variant() {
        let cache = FlatShades::<usize>::default();
        for (index, ao) in [AoShade::Off, AoShade::Positions, AoShade::OpaqueDepth]
            .into_iter()
            .enumerate()
        {
            for radiance in [false, true] {
                let draw = FlatDraw {
                    vertices: 0..3,
                    ao,
                    radiance,
                    indexed_motion: false,
                };
                let failed = draw.select(&cache, None, || anyhow::bail!("pipeline failed"));
                assert_eq!(failed.unwrap_err().to_string(), "pipeline failed");
                let id = index + 3 * usize::from(radiance);
                assert_eq!(draw.select(&cache, None, || Ok(id)).unwrap(), Some(&id));
                let warm = draw.select(&cache, None, || panic!("recompiled flat shade"));
                assert_eq!(warm.unwrap(), Some(&id));
            }
        }
    }
}
