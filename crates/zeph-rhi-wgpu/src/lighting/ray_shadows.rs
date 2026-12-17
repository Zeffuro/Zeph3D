use std::borrow::Cow;

use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use zeph_rhi::{
    Extent, Frame, LIGHTING_BASE_SHADER, LIGHTING_SHADER, LightingFrame, LocalLightUniform,
    MAX_LOCAL_LIGHTS,
};

use crate::visibility::RayMesh;

use super::{Lighting, bind_group, bind_layout, extent_3d, gpu_errors};

mod acceleration;
use acceleration::RayScene;

pub(super) struct RayShadows {
    extent: Extent,
    pub(super) mask: wgpu::TextureView,
    uniforms: wgpu::Buffer,
    half_masks: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    trace: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
    scene: Option<RayScene>,
    group: Option<Group>,
}

struct Group {
    depth: wgpu::TextureView,
    scene: wgpu::Tlas,
    bindings: wgpu::BindGroup,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Inputs {
    inverse: [[f32; 4]; 4],
    eye: [f32; 4],
    extent_count: [u32; 4],
    lights: [LocalLightUniform; MAX_LOCAL_LIGHTS],
}

impl RayShadows {
    pub(super) fn new(device: &wgpu::Device, extent: Extent) -> Self {
        let mask = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Lantern ray mask"),
                size: extent_3d(extent.width, extent.height, 1),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Uint,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let uniforms = buffer(
            "Lantern ray uniforms",
            size_of::<Inputs>() as u64,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let half_masks = buffer(
            "Lantern half-resolution masks",
            4 * u64::from(extent.width.div_ceil(2)) * u64::from(extent.height.div_ceil(2)),
            wgpu::BufferUsages::STORAGE,
        );
        let layout = compute_layout(device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Lantern ray mask pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Lantern ray mask shader"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../shaders/lighting/ray_shadows/trace.wgsl").into(),
            ),
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            extent,
            mask,
            uniforms,
            half_masks,
            layout,
            trace: pipeline("trace"),
            resolve: pipeline("resolve"),
            scene: None,
            group: None,
        }
    }

    fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: Frame<'_>,
        depth: &wgpu::TextureView,
        raster: RayMesh<'_>,
    ) -> Result<()> {
        if !RayScene::prepare(&mut self.scene, device, queue, frame, raster)? {
            self.group = None;
            return Ok(());
        }
        let top = self
            .scene
            .as_ref()
            .and_then(|scene| scene.top.as_ref())
            .unwrap();
        if self
            .group
            .as_ref()
            .is_some_and(|group| &group.scene == top && &group.depth == depth)
        {
            return Ok(());
        }
        let bindings = gpu_errors(device, "binding indexed ray shadows", || {
            bind_group(
                device,
                "Lantern ray mask inputs",
                &self.layout,
                &[
                    self.uniforms.as_entire_binding(),
                    wgpu::BindingResource::TextureView(depth),
                    top.as_binding(),
                    self.half_masks.as_entire_binding(),
                    wgpu::BindingResource::TextureView(&self.mask),
                ],
            )
        })?;
        self.group = Some(Group {
            depth: depth.clone(),
            scene: top.clone(),
            bindings,
        });
        Ok(())
    }

    fn write(&self, queue: &wgpu::Queue, frame: LightingFrame<'_>) {
        let uniforms = frame.uniforms;
        let inputs = Inputs {
            inverse: Mat4::from_cols_array_2d(&uniforms.camera_matrix)
                .inverse()
                .to_cols_array_2d(),
            eye: uniforms.eye,
            extent_count: [
                self.extent.width,
                self.extent.height,
                uniforms.local_light_count[0],
                0,
            ],
            lights: uniforms.local_lights,
        };
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&inputs));
    }

    fn encode(&self, encoder: &mut wgpu::CommandEncoder) {
        let group = &self
            .group
            .as_ref()
            .expect("prepared ray shadow mask")
            .bindings;
        for (label, pipeline, scale) in [
            ("Trace lantern shadows", &self.trace, 2),
            ("Refine lantern shadows", &self.resolve, 1),
        ] {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(label),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(
                self.extent.width.div_ceil(8 * scale),
                self.extent.height.div_ceil(8 * scale),
                1,
            );
        }
    }
}

impl Lighting {
    pub(crate) fn prepare_ray_shadows(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: Frame<'_>,
        raster: Option<RayMesh<'_>>,
    ) -> Result<()> {
        let Some(ray) = &mut self.ray_shadows else {
            return Ok(());
        };
        let (Some(surface), Some(raster), Some(lighting)) = (&self.surface, raster, frame.lighting)
        else {
            ray.group = None;
            return Ok(());
        };
        if self.targets.extent != ray.extent
            || !lighting.vertices.is_empty()
            || !lighting.uses_ao()
            || !lighting.uses_local_shadows()
            || lighting.uniforms.settings[2] != 0.0
        {
            ray.group = None;
            return Ok(());
        }
        ray.prepare(device, queue, frame, surface.depth(), raster)
    }

    pub(crate) fn ray_shadows_active(&self) -> bool {
        self.ray_shadows
            .as_ref()
            .is_some_and(|shadows| shadows.group.is_some())
    }

    pub(crate) fn write_ray_shadows(&self, queue: &wgpu::Queue, frame: LightingFrame<'_>) {
        self.ray_shadows.as_ref().unwrap().write(queue, frame);
    }

    pub(super) fn encode_ray_shadows(&self, encoder: &mut wgpu::CommandEncoder) {
        self.ray_shadows.as_ref().unwrap().encode(encoder);
    }

    pub(super) fn ray_mask(&self) -> Option<&wgpu::TextureView> {
        self.ray_shadows.as_ref().map(|shadows| &shadows.mask)
    }
}

pub(super) fn lighting_source(
    screen_scale: Option<u32>,
    ray: bool,
    material_decals: bool,
) -> Cow<'static, str> {
    let source = if material_decals {
        LIGHTING_SHADER
    } else {
        LIGHTING_BASE_SHADER
    };
    let source = super::screen_ao::sampling(screen_scale, super::surface::sample_pattern(source));
    if !ray {
        return source;
    }
    let standard = "attenuation *= local_shadow_visibility(local, position, geometric);";
    let augmented = "if lighting.local_light_count.y == 0u { attenuation *= local_shadow_visibility(local, position, geometric) * lantern_ray_visibility(i, position); }";
    let shader = source.replace(standard, augmented);
    assert_ne!(shader, source, "ray-shadow lighting hook");
    format!(
        "{shader}\n{}",
        include_str!("../../shaders/lighting/ray_shadows/shade.wgsl")
    )
    .into()
}

fn compute_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let buffer = |ty| wgpu::BindingType::Buffer {
        ty,
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let bindings = [
        buffer(wgpu::BufferBindingType::Uniform),
        wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        wgpu::BindingType::AccelerationStructure {
            vertex_return: false,
        },
        buffer(wgpu::BufferBindingType::Storage { read_only: false }),
        wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::R32Uint,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
    ];
    let entries = std::array::from_fn::<_, 5, _>(|i| wgpu::BindGroupLayoutEntry {
        binding: i as u32,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: bindings[i],
        count: None,
    });
    bind_layout(device, "Lantern ray mask bindings", &entries)
}
