use anyhow::Result;
use zeph_rhi::{
    Draw, ENVIRONMENT_HEIGHT, ENVIRONMENT_LAYERS, ENVIRONMENT_LEVELS, ENVIRONMENT_WIDTH, Extent,
    LightingFrame, LightingUniforms, LightingVertex, MAX_LIGHTING_VERTICES, SHADOW_SIZE,
    TONEMAP_SHADER, environment_bytes,
};

mod bloom;
mod compact_ao;
mod composition;
mod directional_shadow;
mod encode;
mod environment;
mod indexed;
mod indexed_motion;
mod local_shadows;
mod material_decals;
mod materials;
mod pipeline;
mod radiance;
mod ray_shadows;
mod screen_ao;
mod screen_edges;
mod surface;
mod terrain;
mod velocity;
use bloom::Bloom;
use composition::{OverlayPipelines, WorldSprites, create_particle, create_world_guide};
pub(super) use encode::{FrameGeometry, HdrTemporalPass, LightingOutput};
use environment::{ImportedEnvironment, upload_environment_brdf};
use indexed::{IndexedLighting, scene_uniform};
use indexed_motion::IndexedMotion;
pub(super) use indexed_motion::IndexedMotionPrepare;
use local_shadows::LocalShadows;
pub(super) use local_shadows::supports_local_depth_copy;
use material_decals::{DecalBindings, MaterialDecals};
pub(super) use materials::DrawGeometry;
use materials::{MaterialPass, MaterialPipelines, ShadePhase};
use pipeline::pipeline;
use ray_shadows::{RayShadows, lighting_source};
use surface::{AoShade, Surface};
use velocity::HdrVelocity;
pub(super) use velocity::opaque_material;

use crate::{
    attachments::{DEPTH_FORMAT, HDR_FORMAT, attachment},
    gpu_errors,
    texture::queue_sampled_texture_upload,
};

const SAMPLED_ATTACHMENT: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING);
const LIT_VERTEX_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: size_of::<LightingVertex>() as u64,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &wgpu::vertex_attr_array![
        0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32, 4 => Float32
    ],
};
const VERTEX_BUFFERS: [wgpu::VertexBufferLayout<'static>; 1] = [LIT_VERTEX_LAYOUT];

pub(super) struct Lighting {
    uniforms: wgpu::Buffer,
    vertices: wgpu::Buffer,
    scene_layout: wgpu::BindGroupLayout,
    scene_group: wgpu::BindGroup,
    shade_layout: wgpu::BindGroupLayout,
    shade_group: wgpu::BindGroup,
    material_decals: Option<MaterialDecals>,
    environment: wgpu::TextureView,
    environment_brdf: wgpu::TextureView,
    environment_sampler: wgpu::Sampler,
    imported_environment: Option<ImportedEnvironment>,
    resolve_layout: wgpu::BindGroupLayout,
    shadow_map: wgpu::TextureView,
    shadow: wgpu::RenderPipeline,
    shadow_atlas: Option<ShadowAtlas>,
    directional_shadow: std::cell::RefCell<directional_shadow::Cache>,
    local_shadows: Option<LocalShadows>,
    screen_scale: Option<u32>,
    ray_shadows: Option<RayShadows>,
    samples: u32,
    flat_shades: radiance::FlatShades<wgpu::RenderPipeline>,
    terrain_shade: [[Option<wgpu::RenderPipeline>; 3]; 2],
    sky: [Option<wgpu::RenderPipeline>; 2],
    resolve: wgpu::RenderPipeline,
    geometry: wgpu::ShaderModule,
    tonemap: wgpu::ShaderModule,
    bloom: Option<Bloom>,
    surface: Option<Box<Surface>>,
    ao_inverse: Option<[[f32; 4]; 4]>,
    screen_edges: Option<wgpu::RenderPipeline>,
    screen_edges_only_surface: bool,
    materials: MaterialPipelines,
    indexed: IndexedLighting,
    alternate_ao: Option<Box<IndexedLighting>>,
    indexed_motion: Option<IndexedMotion>,
    world_guides: Option<wgpu::RenderPipeline>,
    world_sprites: WorldSprites,
    particles: Option<wgpu::RenderPipeline>,
    overlays: OverlayPipelines,
    velocity: Option<HdrVelocity>,
    targets: Targets,
}

struct Targets {
    extent: Extent,
    hdr: wgpu::TextureView,
    multisampled: Option<wgpu::TextureView>,
    temporal_composition_depth: Option<wgpu::TextureView>,
    resolve_group: wgpu::BindGroup,
    atlas_resolve_group: Option<wgpu::BindGroup>,
}

struct ShadowAtlas {
    clear: wgpu::RenderPipeline,
    view: wgpu::TextureView,
    far: wgpu::RenderPipeline,
    shade_group: wgpu::BindGroup,
}

impl Lighting {
    pub(super) fn new(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        extent: Extent,
        color_format: wgpu::TextureFormat,
        samples: u32,
        ray_shadows: bool,
    ) -> Result<Self> {
        gpu_errors(device, "creating wgpu lighting resources", || {
            let scene_layout = bind_layout(device, "Lighting scene layout", &[scene_uniform()]);
            let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Lighting uniforms"),
                size: size_of::<LightingUniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let scene_group = bind_group(
                device,
                "Lighting scene",
                &scene_layout,
                &[uniforms.as_entire_binding()],
            );
            let vertices = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Lighting vertices"),
                size: (MAX_LIGHTING_VERTICES * size_of::<LightingVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let shadow_map = attachment(
                device,
                "Directional shadow map",
                Extent {
                    width: SHADOW_SIZE,
                    height: SHADOW_SIZE,
                },
                DEPTH_FORMAT,
                1,
                SAMPLED_ATTACHMENT,
            );
            let depth = wgpu::TextureSampleType::Depth;
            let ray_shadows = ray_shadows.then(|| RayShadows::new(device, extent));
            let mut shade_entries = vec![
                texture_binding(0, depth, wgpu::TextureViewDimension::D2),
                texture_binding(
                    1,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2Array,
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_binding(3, depth, wgpu::TextureViewDimension::D2),
                texture_binding(
                    4,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2,
                ),
            ];
            if ray_shadows.is_some() {
                shade_entries.push(texture_binding(
                    5,
                    wgpu::TextureSampleType::Uint,
                    wgpu::TextureViewDimension::D2,
                ));
            }
            let material_decals =
                material_decals::supported(&device.limits(), ray_shadows.is_some()).then(|| {
                    shade_entries.extend(material_decals::layout_entries());
                    MaterialDecals::new(device)
                });
            let shade_layout = bind_layout(device, "Lighting shade layout", &shade_entries);
            let environment = upload_environment(device, queue);
            let environment_brdf = upload_environment_brdf(device, queue);
            let environment_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Lighting environment sampler"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            });
            let shade_group = shade_textures(
                device,
                &shade_layout,
                [&shadow_map, &shadow_map],
                [&environment, &environment_brdf],
                &environment_sampler,
                ray_shadows.as_ref().map(|shadows| &shadows.mask),
                material_decals
                    .as_ref()
                    .map(|decals| decals.disabled(&environment_brdf)),
            );
            let resolve_layout = bind_layout(
                device,
                "Lighting resolve layout",
                &[
                    texture_binding(
                        0,
                        wgpu::TextureSampleType::Float { filterable: false },
                        wgpu::TextureViewDimension::D2,
                    ),
                    texture_binding(1, depth, wgpu::TextureViewDimension::D2),
                ],
            );
            let targets = Targets::new(device, extent, &shadow_map, &resolve_layout);
            let screen_scale = screen_ao::scale(adapter, device);
            let geometry = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Lighting geometry shader"),
                source: wgpu::ShaderSource::Wgsl(lighting_source(
                    screen_scale,
                    ray_shadows.is_some(),
                    material_decals.is_some(),
                )),
            });
            let tonemap = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Lighting tone-map shader"),
                source: wgpu::ShaderSource::Wgsl(TONEMAP_SHADER.into()),
            });
            let shadow = pipeline(
                device,
                &geometry,
                &[Some(&scene_layout)],
                ("vs_shadow", &VERTEX_BUFFERS),
                None,
                true,
                1,
            );
            let resolve = pipeline(
                device,
                &tonemap,
                &[Some(&scene_layout), Some(&resolve_layout)],
                ("vs_resolve", &[]),
                Some(("fs_resolve", color_format)),
                false,
                1,
            );
            queue.submit([]);
            Self {
                uniforms,
                vertices,
                scene_layout,
                scene_group,
                shade_layout,
                shade_group,
                material_decals,
                environment,
                environment_brdf,
                environment_sampler,
                imported_environment: None,
                resolve_layout,
                shadow_map,
                shadow,
                shadow_atlas: None,
                directional_shadow: Default::default(),
                local_shadows: None,
                screen_scale,
                ray_shadows,
                samples,
                flat_shades: Default::default(),
                terrain_shade: Default::default(),
                sky: [None, None],
                resolve,
                geometry,
                tonemap,
                bloom: None,
                surface: None,
                ao_inverse: None,
                screen_edges: None,
                screen_edges_only_surface: false,
                materials: MaterialPipelines::default(),
                indexed: IndexedLighting::default(),
                alternate_ao: None,
                indexed_motion: None,
                world_guides: None,
                world_sprites: WorldSprites::default(),
                particles: None,
                overlays: OverlayPipelines::default(),
                velocity: None,
                targets,
            }
        })
    }

    pub(super) fn prepare_targets(
        &mut self,
        device: &wgpu::Device,
        extent: Extent,
        sorted_samples: u32,
    ) -> Result<()> {
        if self.targets.extent != extent {
            self.targets = gpu_errors(device, "resizing wgpu lighting targets", || {
                let mut targets =
                    Targets::new(device, extent, &self.shadow_map, &self.resolve_layout);
                if let Some(atlas) = &self.shadow_atlas {
                    targets.atlas_resolve_group = Some(resolve_textures(
                        device,
                        &self.resolve_layout,
                        &targets.hdr,
                        &atlas.view,
                    ));
                }
                targets
            })?;
        }
        if sorted_samples == 1 {
            self.targets.multisampled = None;
        } else if self.targets.multisampled.is_none() {
            self.targets.multisampled = Some(gpu_errors(
                device,
                "creating wgpu multisampled HDR color",
                || {
                    attachment(
                        device,
                        "Lighting multisampled HDR color",
                        extent,
                        HDR_FORMAT,
                        sorted_samples,
                        wgpu::TextureUsages::RENDER_ATTACHMENT,
                    )
                },
            )?);
        }
        Ok(())
    }

    pub(super) fn discard_multisampled_color(&mut self) {
        self.targets.multisampled = None;
    }

    pub(super) fn hdr_color(&self) -> &wgpu::TextureView {
        &self.targets.hdr
    }

    pub(super) fn prepare_shadow_atlas(&mut self, device: &wgpu::Device) -> Result<()> {
        if self.shadow_atlas.is_none() {
            let side = zeph_rhi::cascade_tile_size();
            anyhow::ensure!(
                2 * side <= device.limits().max_texture_dimension_2d,
                "directional atlas exceeds adapter limit, use ZEPH_CASCADE_SIZE=1024"
            );
            let (atlas, resolve_group) =
                gpu_errors(device, "creating wgpu directional shadow atlas", || {
                    let view = attachment(
                        device,
                        "Directional shadow atlas",
                        Extent {
                            width: 2 * side,
                            height: side,
                        },
                        DEPTH_FORMAT,
                        1,
                        SAMPLED_ATTACHMENT,
                    );
                    let far = pipeline(
                        device,
                        &self.geometry,
                        &[Some(&self.scene_layout)],
                        ("vs_shadow_far", &VERTEX_BUFFERS),
                        None,
                        true,
                        1,
                    );
                    let shade_group = shade_textures(
                        device,
                        &self.shade_layout,
                        [&view, &view],
                        [&self.environment, &self.environment_brdf],
                        &self.environment_sampler,
                        self.ray_mask(),
                        self.disabled_material_decals(),
                    );
                    let resolve_group =
                        resolve_textures(device, &self.resolve_layout, &self.targets.hdr, &view);
                    (
                        ShadowAtlas {
                            clear: directional_shadow::tile_clear(device),
                            view,
                            far,
                            shade_group,
                        },
                        resolve_group,
                    )
                })?;
            self.shadow_atlas = Some(atlas);
            self.targets.atlas_resolve_group = Some(resolve_group);
        }
        Ok(())
    }

    pub(super) fn write(
        &self,
        queue: &wgpu::Queue,
        mut lighting: LightingFrame<'_>,
        flat_vertices: bool,
    ) {
        if let Some(inverse) = self.ao_inverse {
            lighting.uniforms.sky_matrix = inverse;
        }
        lighting
            .uniforms
            .cull_lights_for_upload(self.targets.extent);
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&lighting.uniforms));
        if flat_vertices {
            queue.write_buffer(&self.vertices, 0, bytemuck::cast_slice(lighting.vertices));
        }
    }

    fn disabled_material_decals(&self) -> Option<DecalBindings<'_>> {
        self.material_decals
            .as_ref()
            .map(|decals| decals.disabled(&self.environment_brdf))
    }

    pub(super) fn prepare_bloom(
        &mut self,
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        source: Extent,
    ) -> Result<()> {
        let extent = zeph_rhi::bloom_extent(source);
        if let Some(bloom) = &mut self.bloom {
            return bloom.resize(device, extent);
        }
        self.bloom = Some(gpu_errors(device, "creating wgpu bloom resources", || {
            Bloom::new(
                device,
                extent,
                color_format,
                &self.tonemap,
                &self.scene_layout,
                &self.resolve_layout,
            )
        })?);
        Ok(())
    }

    pub(super) fn prepare_surface(
        &mut self,
        device: &wgpu::Device,
        opaque_depth: bool,
    ) -> Result<()> {
        let extent = self.targets.extent;
        let sampled_depth = self.ray_shadows.is_some() || opaque_depth;
        if self.surface.is_none() {
            self.surface = Some(gpu_errors(device, "creating wgpu AO resources", || {
                Box::new(Surface::new(
                    device,
                    extent,
                    (&self.geometry, &self.uniforms),
                    &self.scene_layout,
                    (sampled_depth, self.ao_inverse.is_some(), self.screen_scale),
                ))
            })?);
        }
        let surface = self.surface.as_mut().unwrap();
        surface.prepare_targets(
            device,
            extent,
            sampled_depth,
            opaque_depth,
            self.ao_inverse.is_some(),
        )
    }

    pub(super) fn uses_opaque_ao_depth(&self) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|surface| surface.shade_mode() == AoShade::OpaqueDepth)
    }

    pub(super) fn release_opaque_ao_depth(&mut self) {
        if let Some(surface) = &mut self.surface {
            surface.release_opaque_depth(self.ray_shadows.is_some());
        }
    }

    pub(super) fn prepare_materials(
        &mut self,
        device: &wgpu::Device,
        material_layout: &wgpu::BindGroupLayout,
        lighting: LightingFrame<'_>,
        (samples, coverage, uses_surface): (u32, bool, bool),
        radiance: bool,
    ) -> Result<()> {
        let surface = lighting
            .uses_ao()
            .then(|| self.surface.as_deref().expect("AO resources were prepared"));
        let ao = surface.map_or(AoShade::Off, Surface::shade_mode);
        self.materials.prepare(
            device,
            &self.geometry,
            [
                Some(&self.scene_layout),
                Some(&self.shade_layout),
                surface.map(|surface| surface.shade_layout(ao)),
                Some(material_layout),
            ],
            lighting.uses_cascaded_shadows(),
            lighting.uses_local_shadows(),
            (samples, coverage, ao, uses_surface, radiance),
        )
    }

    pub(super) fn prepare_composition(
        &mut self,
        device: &wgpu::Device,
        texture_layout: &wgpu::BindGroupLayout,
        lighting: LightingFrame<'_>,
        (format, samples): (wgpu::TextureFormat, u32),
        draws: &[Draw],
        composition_depth: bool,
    ) -> Result<()> {
        if self.world_guides.is_none()
            && lighting.shows_world_guides()
            && draws.iter().any(Draw::is_hdr_world_guide)
        {
            self.world_guides = Some(create_world_guide(device, samples)?);
        }
        if composition_depth
            && lighting.shows_world_guides()
            && self.targets.temporal_composition_depth.is_none()
            && draws.iter().any(Draw::writes_hdr_composition_depth)
        {
            self.targets.temporal_composition_depth = Some(gpu_errors(
                device,
                "creating wgpu HDR temporal composition depth",
                || {
                    attachment(
                        device,
                        "HDR temporal composition depth",
                        self.targets.extent,
                        DEPTH_FORMAT,
                        1,
                        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
                    )
                },
            )?);
        }
        if lighting.shows_world_guides() {
            self.world_sprites
                .prepare(device, texture_layout, draws, samples)?;
        }
        if self.particles.is_none()
            && lighting.shows_particles()
            && draws.iter().any(Draw::is_particle)
        {
            self.particles = Some(create_particle(
                device,
                &self.geometry,
                &self.scene_layout,
                samples,
            )?);
        }
        if lighting.shows_overlay() {
            self.overlays
                .prepare(device, &self.scene_layout, texture_layout, format, draws)?;
        }
        Ok(())
    }
}

impl Targets {
    fn new(
        device: &wgpu::Device,
        extent: Extent,
        shadow_map: &wgpu::TextureView,
        resolve_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let hdr = attachment(
            device,
            "Lighting HDR color",
            extent,
            HDR_FORMAT,
            1,
            SAMPLED_ATTACHMENT,
        );
        let resolve_group = resolve_textures(device, resolve_layout, &hdr, shadow_map);
        Self {
            extent,
            hdr,
            multisampled: None,
            temporal_composition_depth: None,
            resolve_group,
            atlas_resolve_group: None,
        }
    }
}

fn shadow_tile(pass: &mut wgpu::RenderPass<'_>, x: u32, y: u32, side: u32) {
    pass.set_viewport(x as f32, y as f32, side as f32, side as f32, 0.0, 1.0);
    pass.set_scissor_rect(x, y, side, side);
}

fn shade_textures(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    [shadow, local]: [&wgpu::TextureView; 2],
    [environment, brdf]: [&wgpu::TextureView; 2],
    sampler: &wgpu::Sampler,
    ray_mask: Option<&wgpu::TextureView>,
    decals: Option<DecalBindings<'_>>,
) -> wgpu::BindGroup {
    use wgpu::BindingResource::{Sampler, TextureView};
    let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
    let mut entries = Vec::with_capacity(11);
    entries.extend([
        entry(0, TextureView(shadow)),
        entry(1, TextureView(environment)),
        entry(2, Sampler(sampler)),
        entry(3, TextureView(local)),
        entry(4, TextureView(brdf)),
    ]);
    if let Some(view) = ray_mask {
        entries.push(entry(5, TextureView(view)));
    }
    if let Some(decals) = decals {
        entries.extend([
            entry(6, TextureView(decals.color)),
            entry(7, TextureView(decals.data)),
            entry(8, Sampler(decals.sampler)),
            entry(9, decals.projectors.as_entire_binding()),
            entry(10, decals.tiles.as_entire_binding()),
        ]);
    }
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Lighting shade textures"),
        layout,
        entries: &entries,
    })
}

fn resolve_textures(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    hdr: &wgpu::TextureView,
    shadow: &wgpu::TextureView,
) -> wgpu::BindGroup {
    bind_group(
        device,
        "Lighting resolve textures",
        layout,
        &[
            wgpu::BindingResource::TextureView(hdr),
            wgpu::BindingResource::TextureView(shadow),
        ],
    )
}

fn upload_environment(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Lighting environment maps"),
        size: extent_3d(ENVIRONMENT_WIDTH, ENVIRONMENT_HEIGHT, ENVIRONMENT_LAYERS),
        mip_level_count: ENVIRONMENT_LEVELS,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue_sampled_texture_upload(queue, false, || {
        for level in 0..ENVIRONMENT_LEVELS {
            let width = (ENVIRONMENT_WIDTH >> level).max(1);
            let height = (ENVIRONMENT_HEIGHT >> level).max(1);
            for layer in 0..ENVIRONMENT_LAYERS {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: level,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &environment_bytes(layer, level),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * 4),
                        rows_per_image: Some(height),
                    },
                    extent_3d(width, height, 1),
                );
            }
        }
    });
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

fn extent_3d(width: u32, height: u32, depth_or_array_layers: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers,
    }
}

fn texture_binding(
    binding: u32,
    sample_type: wgpu::TextureSampleType,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        },
        count: None,
    }
}

fn bind_layout(
    device: &wgpu::Device,
    label: &str,
    entries: &[wgpu::BindGroupLayoutEntry],
) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries,
    })
}

fn bind_group(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    bindings: &[wgpu::BindingResource<'_>],
) -> wgpu::BindGroup {
    let entries: Vec<_> = bindings
        .iter()
        .cloned()
        .enumerate()
        .map(|(binding, resource)| wgpu::BindGroupEntry {
            binding: binding as u32,
            resource,
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &entries,
    })
}

fn depth_attachment(
    view: &wgpu::TextureView,
    store: wgpu::StoreOp,
) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load: wgpu::LoadOp::Clear(0.0),
            store,
        }),
        stencil_ops: None,
    }
}
