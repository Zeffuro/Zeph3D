use anyhow::Result;
use zeph_rhi::{ENVIRONMENT_BRDF_SIZE, LightingFrame, TextureHandle, environment_brdf_bytes};

use crate::texture::queue_sampled_texture_upload;

use super::{DEPTH_FORMAT, HDR_FORMAT, Lighting, extent_3d, gpu_errors, shade_textures};

pub(super) fn upload_environment_brdf(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> wgpu::TextureView {
    let size = ENVIRONMENT_BRDF_SIZE;
    let extent = extent_3d(size, size, 1);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Environment BRDF lookup"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue_sampled_texture_upload(queue, false, || {
        queue.write_texture(
            texture.as_image_copy(),
            environment_brdf_bytes(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size * 8),
                rows_per_image: Some(size),
            },
            extent,
        );
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

pub(super) struct ImportedEnvironment {
    handle: TextureHandle,
    shade_groups: [Option<wgpu::BindGroup>; 4],
}

impl Lighting {
    pub(crate) fn prepare_environment(
        &mut self,
        device: &wgpu::Device,
        scene: &LightingFrame<'_>,
        handle: TextureHandle,
        view: &wgpu::TextureView,
    ) -> Result<()> {
        let variant = shade_variant(scene);
        if self
            .imported_environment
            .as_ref()
            .is_some_and(|environment| {
                environment.handle == handle && environment.shade_groups[variant].is_some()
            })
        {
            return Ok(());
        }

        let directional = if scene.uses_cascaded_shadows() {
            &self
                .shadow_atlas
                .as_ref()
                .expect("prepared shadow atlas")
                .view
        } else {
            &self.shadow_map
        };
        let local = if scene.uses_local_shadows() {
            &self
                .local_shadows
                .as_ref()
                .expect("prepared local shadow atlas")
                .view
        } else {
            directional
        };
        let group = gpu_errors(device, "binding wgpu HDR environment", || {
            shade_textures(
                device,
                &self.shade_layout,
                [directional, local],
                [view, &self.environment_brdf],
                &self.environment_sampler,
                self.ray_mask(),
                self.disabled_material_decals(),
            )
        })?;
        if let Some(environment) = &mut self.imported_environment
            && environment.handle == handle
        {
            environment.shade_groups[variant] = Some(group);
        } else {
            let mut shade_groups = [None, None, None, None];
            shade_groups[variant] = Some(group);
            self.imported_environment = Some(ImportedEnvironment {
                handle,
                shade_groups,
            });
        }
        Ok(())
    }

    pub(crate) fn forget_environment(&mut self, handle: TextureHandle) {
        if self
            .imported_environment
            .as_ref()
            .is_some_and(|environment| environment.handle == handle)
        {
            self.imported_environment = None;
        }
    }

    pub(super) fn environment_shade_group(
        &self,
        scene: &LightingFrame<'_>,
        handle: TextureHandle,
    ) -> &wgpu::BindGroup {
        self.imported_environment
            .as_ref()
            .filter(|environment| environment.handle == handle)
            .and_then(|environment| environment.shade_groups[shade_variant(scene)].as_ref())
            .expect("prepared HDR environment")
    }

    pub(crate) fn prepare_sky(
        &mut self,
        device: &wgpu::Device,
        samples: u32,
        indexed_motion: bool,
    ) -> Result<()> {
        let slot = &mut self.sky[usize::from(indexed_motion)];
        if slot.is_none() {
            let pipeline = gpu_errors(device, "creating wgpu HDR sky pipeline", || {
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("HDR sky layout"),
                    bind_group_layouts: &[Some(&self.scene_layout), Some(&self.shade_layout)],
                    immediate_size: 0,
                });
                let targets = [
                    Some(HDR_FORMAT.into()),
                    Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::empty(),
                    }),
                ];
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("HDR sky pipeline"),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &self.geometry,
                        entry_point: Some("vs_sky"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.geometry,
                        entry_point: Some("fs_sky"),
                        compilation_options: Default::default(),
                        targets: &targets[..1 + usize::from(indexed_motion)],
                    }),
                    primitive: Default::default(),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(wgpu::CompareFunction::Always),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                    multiview_mask: None,
                    cache: None,
                })
            })?;
            *slot = Some(pipeline);
        }
        Ok(())
    }
}

fn shade_variant(scene: &LightingFrame<'_>) -> usize {
    (usize::from(scene.uses_cascaded_shadows()) << 1) | usize::from(scene.uses_local_shadows())
}
