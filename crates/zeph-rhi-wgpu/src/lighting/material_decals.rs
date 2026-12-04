use anyhow::{Context, Result, ensure};
use zeph_rhi::{
    Extent, LightingFrame, MaterialDecalFrame, MaterialDecalTiles, MaterialDecalUniform,
    TextureHandle,
};

use super::{Lighting, gpu_errors, shade_textures, texture_binding};
use crate::texture::Textures;

const PROJECTOR_SIZE: u64 = size_of::<MaterialDecalUniform>() as u64;
const TILES_SIZE: u64 = size_of::<MaterialDecalTiles>() as u64;

pub(super) struct MaterialDecals {
    zero: wgpu::Buffer,
    sampler: wgpu::Sampler,
    active: Option<Active>,
}

struct Active {
    projectors: wgpu::Buffer,
    tiles: wgpu::Buffer,
    group: Option<Group>,
}

struct Group {
    key: ShadeKey,
    bindings: wgpu::BindGroup,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ShadeKey {
    color: TextureHandle,
    data: TextureHandle,
    environment: Option<TextureHandle>,
    cascaded: bool,
    local_shadows: bool,
}

pub(super) struct DecalBindings<'a> {
    pub color: &'a wgpu::TextureView,
    pub data: &'a wgpu::TextureView,
    pub sampler: &'a wgpu::Sampler,
    pub projectors: &'a wgpu::Buffer,
    pub tiles: &'a wgpu::Buffer,
}

pub(super) fn supported(limits: &wgpu::Limits, ray_shadows: bool) -> bool {
    limits.max_bindings_per_bind_group >= 11
        && limits.max_sampled_textures_per_shader_stage >= 14 + u32::from(ray_shadows)
        && limits.max_samplers_per_shader_stage >= 7
        && limits.max_uniform_buffers_per_shader_stage >= 5
        && limits.max_uniform_buffer_binding_size >= TILES_SIZE.max(PROJECTOR_SIZE)
}

pub(super) fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 5] {
    let texture = |binding| {
        texture_binding(
            binding,
            wgpu::TextureSampleType::Float { filterable: true },
            wgpu::TextureViewDimension::D2,
        )
    };
    let uniform = |binding, size| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: wgpu::BufferSize::new(size),
        },
        count: None,
    };
    [
        texture(6),
        texture(7),
        wgpu::BindGroupLayoutEntry {
            binding: 8,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        },
        uniform(9, PROJECTOR_SIZE),
        uniform(10, TILES_SIZE),
    ]
}

impl MaterialDecals {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let zero = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Disabled material decals"),
            size: TILES_SIZE.max(PROJECTOR_SIZE),
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Projected material decal atlas sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            zero,
            sampler,
            active: None,
        }
    }

    pub(super) fn disabled<'a>(&'a self, placeholder: &'a wgpu::TextureView) -> DecalBindings<'a> {
        DecalBindings {
            color: placeholder,
            data: placeholder,
            sampler: &self.sampler,
            projectors: &self.zero,
            tiles: &self.zero,
        }
    }

    fn release_group(&mut self) {
        if let Some(active) = &mut self.active {
            active.group = None;
        }
    }

    pub(super) fn group(&self) -> Option<&wgpu::BindGroup> {
        self.active
            .as_ref()?
            .group
            .as_ref()
            .map(|group| &group.bindings)
    }
}

impl Active {
    fn new(device: &wgpu::Device) -> Self {
        let buffer = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        Self {
            projectors: buffer("Material decal projectors", PROJECTOR_SIZE),
            tiles: buffer("Material decal tile masks", TILES_SIZE),
            group: None,
        }
    }

    fn write(&self, queue: &wgpu::Queue, frame: MaterialDecalFrame<'_>, extent: Extent) {
        if frame.projectors.count_and_grid[2] == 0 {
            queue.write_buffer(&self.projectors, 0, bytemuck::bytes_of(frame.projectors));
        } else if frame.grid_extent == extent {
            queue.write_buffer(&self.projectors, 0, bytemuck::bytes_of(frame.projectors));
            queue.write_buffer(&self.tiles, 0, bytemuck::bytes_of(frame.tiles));
        } else {
            let mut unbinned = *frame.projectors;
            unbinned.count_and_grid[2..].fill(0);
            queue.write_buffer(&self.projectors, 0, bytemuck::bytes_of(&unbinned));
        }
    }
}

impl Lighting {
    pub(crate) fn prepare_material_decals(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: LightingFrame<'_>,
        textures: &Textures,
    ) -> Result<()> {
        let Some(frame) = scene
            .material_decals
            .filter(|frame| frame.projectors.count_and_grid[0] != 0)
        else {
            if let Some(decals) = &mut self.material_decals {
                decals.release_group();
            }
            return Ok(());
        };
        let decals = self.material_decals.as_mut().context(
            "this GPU does not support projected material decals in the wgpu HDR renderer",
        )?;
        let key = ShadeKey {
            color: frame.color_atlas,
            data: frame.data_atlas,
            environment: scene.environment,
            cascaded: scene.uses_cascaded_shadows(),
            local_shadows: scene.uses_local_shadows(),
        };
        if decals.active.is_none() {
            decals.active = Some(gpu_errors(
                device,
                "allocating wgpu material decal uniforms",
                || Active::new(device),
            )?);
        }
        let active = decals.active.as_mut().unwrap();
        if active.group.as_ref().is_none_or(|group| group.key != key) {
            let color = textures
                .sampled_view(key.color)
                .context("projected material decal color atlas")?;
            let data = textures
                .sampled_view(key.data)
                .context("projected material decal data atlas")?;
            use wgpu::TextureFormat::{Bc7RgbaUnorm, Bc7RgbaUnormSrgb, Rgba8Unorm, Rgba8UnormSrgb};
            ensure!(
                matches!(color.texture().format(), Rgba8UnormSrgb | Bc7RgbaUnormSrgb)
                    && matches!(data.texture().format(), Rgba8Unorm | Bc7RgbaUnorm),
                "projected material decal atlases require sRGB color and linear data",
            );
            let directional = if key.cascaded {
                &self
                    .shadow_atlas
                    .as_ref()
                    .expect("prepared shadow atlas")
                    .view
            } else {
                &self.shadow_map
            };
            let local = if key.local_shadows {
                &self
                    .local_shadows
                    .as_ref()
                    .expect("prepared local shadow atlas")
                    .view
            } else {
                directional
            };
            let environment = key
                .environment
                .map(|handle| textures.environment_view(handle))
                .transpose()?
                .unwrap_or(&self.environment);
            let bindings = gpu_errors(device, "binding wgpu projected material decals", || {
                shade_textures(
                    device,
                    &self.shade_layout,
                    [directional, local],
                    [environment, &self.environment_brdf],
                    &self.environment_sampler,
                    self.ray_shadows.as_ref().map(|shadows| &shadows.mask),
                    Some(DecalBindings {
                        color,
                        data,
                        sampler: &decals.sampler,
                        projectors: &active.projectors,
                        tiles: &active.tiles,
                    }),
                )
            })?;
            active.group = Some(Group { key, bindings });
        }
        active.write(queue, frame, self.targets.extent);
        Ok(())
    }

    pub(crate) fn retire_material_decal_texture(&mut self, handle: TextureHandle) {
        if let Some(decals) = &mut self.material_decals
            && let Some(active) = &mut decals.active
            && active.group.as_ref().is_some_and(|group| {
                group.key.color == handle
                    || group.key.data == handle
                    || group.key.environment == Some(handle)
            })
        {
            active.group = None;
        }
    }
}
