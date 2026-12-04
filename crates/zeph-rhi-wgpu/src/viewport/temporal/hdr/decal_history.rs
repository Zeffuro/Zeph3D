use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use zeph_rhi::{MAX_MATERIAL_DECALS, MaterialDecalFrame, MaterialDecalTiles};

use super::{Inputs, LINEAR_FORMAT, bind, gpu_errors, pipeline, target, texture, uniform};

pub(super) struct DecalHistory {
    pub pipeline: wgpu::RenderPipeline,
    projectors: wgpu::Buffer,
    tiles: wgpu::Buffer,
}

pub(super) fn shader(device: &wgpu::Device) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("HDR material decal history"),
        source: wgpu::ShaderSource::Wgsl(
            concat!(
                include_str!("../../../../shaders/viewport/temporal/settings.wgsl"),
                include_str!("../../../../shaders/viewport/temporal/resolve.wgsl"),
                include_str!("../../../../shaders/viewport/temporal/hdr/decal_history.wgsl")
            )
            .into(),
        ),
    })
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct InputsUniform {
    current_world_from_clip: [[f32; 4]; 4],
    previous_world_from_clip: [[f32; 4]; 4],
    count_and_grid: [u32; 4],
    local_from_world: [[[f32; 4]; 4]; MAX_MATERIAL_DECALS],
}

impl DecalHistory {
    pub fn new(device: &wgpu::Device) -> Result<Self> {
        gpu_errors(
            device,
            "creating HDR material decal temporal resolve",
            || {
                let pipeline = pipeline(
                    device,
                    &shader(device),
                    ("HDR material decal temporal resolve", None),
                    ("vs_fullscreen", "fs_resolve_decal_history"),
                    &[],
                    &[target(LINEAR_FORMAT)],
                    None,
                );
                let buffer = |label, size: usize| {
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some(label),
                        size: size as u64,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                };
                Self {
                    pipeline,
                    projectors: buffer("HDR material decal history", size_of::<InputsUniform>()),
                    tiles: buffer(
                        "HDR material decal history tiles",
                        size_of::<MaterialDecalTiles>(),
                    ),
                }
            },
        )
    }

    #[cfg(windows)]
    pub(super) fn bind_response(
        &self,
        device: &wgpu::Device,
        pipeline: &wgpu::RenderPipeline,
        input: &Inputs<'_>,
        write: usize,
    ) -> wgpu::BindGroup {
        bind(
            device,
            pipeline,
            "HDR decal response input",
            &[
                texture(1, input.motion),
                uniform(3, input.settings),
                texture(5, input.depth[write]),
                texture(6, input.depth[write ^ 1]),
                uniform(7, &self.projectors),
                uniform(8, &self.tiles),
            ],
        )
    }

    pub fn bind(&self, device: &wgpu::Device, input: &Inputs<'_>, write: usize) -> wgpu::BindGroup {
        let previous = write ^ 1;
        bind(
            device,
            &self.pipeline,
            "HDR material decal temporal input",
            &[
                texture(0, input.source),
                texture(1, input.motion),
                texture(2, input.color[previous]),
                uniform(3, input.settings),
                texture(5, input.depth[write]),
                texture(6, input.depth[previous]),
                uniform(7, &self.projectors),
                uniform(8, &self.tiles),
            ],
        )
    }

    pub fn write(
        &self,
        queue: &wgpu::Queue,
        [current, previous]: [Mat4; 2],
        frame: MaterialDecalFrame<'_>,
        use_tiles: bool,
        zero: bool,
    ) {
        let mut count_and_grid = frame.projectors.count_and_grid;
        if zero {
            count_and_grid.fill(0);
        } else if use_tiles && count_and_grid[2] != 0 {
            queue.write_buffer(&self.tiles, 0, bytemuck::bytes_of(frame.tiles));
        } else {
            count_and_grid[2..].fill(0);
        }
        let uniforms = InputsUniform {
            current_world_from_clip: current.inverse().to_cols_array_2d(),
            previous_world_from_clip: previous.inverse().to_cols_array_2d(),
            count_and_grid,
            local_from_world: frame
                .projectors
                .projectors
                .map(|projector| projector.local_from_world),
        };
        queue.write_buffer(&self.projectors, 0, bytemuck::bytes_of(&uniforms));
    }
}
