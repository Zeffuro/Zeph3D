use anyhow::Result;
use wgpu::util::DeviceExt;
use zeph_rhi::{
    AlphaMode, Draw, Frame, INDEXED_HDR_WGSL, IndexedTransparency, LightingUniforms,
    MAX_LOCAL_SHADOW_FACES,
};

use super::{
    AoShade, HDR_FORMAT, Lighting, MaterialPass, ShadePhase, bind_layout, lighting_source,
    materials::coverage_fragment,
    pipeline::{geometry_pipeline, geometry_pipeline_targets},
};
use crate::{
    gpu_errors,
    visibility::{
        INDEXED_BASIS_BUFFERS, INDEXED_MATERIAL_BUFFERS, IndexedCamera, IndexedGeometry,
        IndexedShadeSubmission, draw_run,
    },
    weighted,
};

type Pipelines = [wgpu::RenderPipeline; 2];
type VisibilityStorage<'a> = Option<[&'a wgpu::Buffer; 2]>;
pub(super) const RADIANCE_BINDING: u32 = 4;

#[derive(Default)]
pub(super) struct IndexedLighting {
    shader: Option<wgpu::ShaderModule>,
    indirect: Option<IndexedScene>,
    local: Option<LocalScene>,
    shadows: [[Option<Pipelines>; 3]; 2],
    cameras: [CameraPipelines; 3],
    blends: [[[Option<wgpu::RenderPipeline>; 2]; 2]; 2],
}

#[derive(Default)]
struct CameraPipelines {
    shades: [CameraShades; 2],
    radiance_scene: Option<IndexedScene>,
    surface: Option<Pipelines>,
}

#[derive(Default)]
struct CameraShades {
    shades: [Option<Pipelines>; 3],
    solid_shades: [Option<wgpu::RenderPipeline>; 3],
    coverage: [Option<wgpu::RenderPipeline>; 2],
}

struct IndexedScene {
    layout: wgpu::BindGroupLayout,
    group: wgpu::BindGroup,
    visibility: Option<[wgpu::Buffer; 2]>,
    radiance: Option<wgpu::Buffer>,
}

struct LocalScene {
    layout: wgpu::BindGroupLayout,
    group: wgpu::BindGroup,
    stride: u32,
}

impl Lighting {
    pub(crate) fn prepare_indexed(
        &mut self,
        device: &wgpu::Device,
        material_layout: &wgpu::BindGroupLayout,
        frame: Frame<'_>,
        (samples, coverage, uses_surface): (u32, bool, bool),
        (camera, radiance): (IndexedCamera<'_>, Option<&wgpu::Buffer>),
        blend: Option<IndexedTransparency>,
    ) -> Result<()> {
        let lighting = frame.lighting.expect("validated indexed HDR frame");
        let indexed = &mut self.indexed;
        if indexed.shader.is_none() {
            indexed.shader = Some(gpu_errors(device, "creating indexed HDR shader", || {
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Indexed HDR shader"),
                    source: wgpu::ShaderSource::Wgsl(
                        [
                            lighting_source(
                                self.ray_shadows.is_some(),
                                self.material_decals.is_some(),
                            )
                            .as_ref(),
                            INDEXED_HDR_WGSL,
                            include_str!("../../shaders/visibility/indexed_hdr.wgsl"),
                        ]
                        .join("\n")
                        .into(),
                    ),
                })
            })?);
        }
        let shader = indexed.shader.as_ref().unwrap();
        let surface = lighting.uses_ao().then(|| self.surface.as_ref().unwrap());
        let ao_mode = surface.map_or(AoShade::Off, |surface| surface.shade_mode());
        let ao = ao_mode.enabled();
        let surface = surface.map(|surface| surface.shade_layout(ao_mode));
        let fragment = match ao_mode {
            AoShade::Off => "fs_hdr_material",
            AoShade::Positions => "fs_hdr_material_ao",
            AoShade::OpaqueDepth => "fs_hdr_material_ao_depth",
        };
        let uses_basis = frame
            .visibility
            .and_then(|batch| batch.resident_instances())
            .is_some_and(|resident| !resident.bases().is_empty());
        if let Some(mode) = blend {
            debug_assert!(ao_mode != AoShade::OpaqueDepth);
            let blend =
                &mut indexed.blends[usize::from(uses_basis)][usize::from(ao)][blend_index(mode)];
            if blend.is_none() {
                let layouts = [
                    Some(&self.scene_layout),
                    Some(&self.shade_layout),
                    surface,
                    Some(material_layout),
                ];
                let entry = if uses_basis {
                    "vs_hdr_indexed_blend_basis"
                } else {
                    "vs_hdr_indexed_blend"
                };
                let vertex = (entry, material_buffers(uses_basis));
                let depth = Some(AlphaMode::Blend);
                *blend = Some(gpu_errors(
                    device,
                    "creating indexed HDR blend pipeline",
                    || match mode {
                        IndexedTransparency::Sorted => geometry_pipeline(
                            device,
                            shader,
                            &layouts,
                            vertex,
                            Some((fragment, Some(HDR_FORMAT))),
                            depth,
                            samples,
                        ),
                        IndexedTransparency::Weighted => {
                            let fragment = if ao {
                                "fs_hdr_indexed_weighted_ao"
                            } else {
                                "fs_hdr_indexed_weighted"
                            };
                            geometry_pipeline_targets(
                                device,
                                shader,
                                &layouts,
                                vertex,
                                Some((fragment, &weighted::COLOR_TARGETS)),
                                depth,
                                samples,
                            )
                        }
                    },
                )?);
            }
        }
        if lighting.uses_local_shadows() && indexed.local.is_none() {
            indexed.local = Some(gpu_errors(
                device,
                "creating indexed local shadow face bindings",
                || LocalScene::new(device, &self.uniforms),
            )?);
        }
        let shadow_entries = [
            (
                ["vs_hdr_indexed_shadow", "vs_hdr_indexed_shadow_basis"],
                Some(&self.scene_layout),
            ),
            (
                [
                    "vs_hdr_indexed_shadow_far",
                    "vs_hdr_indexed_shadow_far_basis",
                ],
                lighting
                    .uses_cascaded_shadows()
                    .then_some(&self.scene_layout),
            ),
            (
                [
                    "vs_hdr_indexed_local_shadow",
                    "vs_hdr_indexed_local_shadow_basis",
                ],
                indexed.local.as_ref().map(|local| &local.layout),
            ),
        ];
        for variant in 0..=usize::from(uses_basis) {
            let buffers = material_buffers(variant != 0);
            for (slot, (entries, layout)) in indexed.shadows[variant].iter_mut().zip(shadow_entries)
            {
                if let Some(layout) = layout
                    && slot.is_none()
                {
                    *slot = Some(gpu_errors(
                        device,
                        "creating indexed HDR shadow pipelines",
                        || {
                            ["fs_hdr_shadow", "fs_hdr_indexed_shadow_mask"].map(|fragment| {
                                geometry_pipeline(
                                    device,
                                    shader,
                                    &[Some(layout), None, None, Some(material_layout)],
                                    (entries[variant], buffers),
                                    Some((fragment, None)),
                                    Some(AlphaMode::Opaque),
                                    1,
                                )
                            })
                        },
                    )?);
                }
            }
        }

        let storage = if let IndexedCamera::Indirect { storage, .. } = camera {
            IndexedScene::prepare(
                &mut indexed.indirect,
                device,
                &self.uniforms,
                Some(storage),
                None,
            )?;
            Some(storage)
        } else {
            None
        };
        let indirect = storage.is_some();
        let camera_pipelines = &mut indexed.cameras[camera_variant(camera)];
        let (scene, entries, buffers) = if indirect {
            (
                &indexed.indirect.as_ref().unwrap().layout,
                ["vs_hdr_indexed_indirect", "vs_hdr_indexed_indirect_mask"],
                &INDEXED_MATERIAL_BUFFERS[..1],
            )
        } else if camera.has_basis() {
            (
                &self.scene_layout,
                ["vs_hdr_indexed_material_basis", "vs_hdr_indexed_mask_basis"],
                &INDEXED_BASIS_BUFFERS[..],
            )
        } else {
            (
                &self.scene_layout,
                ["vs_hdr_indexed_material", "vs_hdr_indexed_mask"],
                &INDEXED_MATERIAL_BUFFERS[..],
            )
        };
        let create = |scene, vertex, fragment, shade, surface, samples| {
            geometry_pipeline(
                device,
                shader,
                &[Some(scene), shade, surface, Some(material_layout)],
                (vertex, buffers),
                Some((fragment, Some(HDR_FORMAT))),
                Some(AlphaMode::Opaque),
                samples,
            )
        };
        if uses_surface && camera_pipelines.surface.is_none() {
            camera_pipelines.surface = Some(gpu_errors(
                device,
                "creating indexed HDR surface fill pipelines",
                || entries.map(|vertex| create(scene, vertex, "fs_hdr_surface", None, None, 1)),
            )?);
        }
        let radiance = radiance.filter(|_| !matches!(camera, IndexedCamera::Empty));
        let (scene, entries) = if let Some(buffer) = radiance {
            let current = &mut camera_pipelines.radiance_scene;
            IndexedScene::prepare(current, device, &self.uniforms, storage, Some(buffer))?;
            let entries = if indirect {
                [
                    "vs_hdr_indexed_indirect_radiance",
                    "vs_hdr_indexed_indirect_radiance_mask",
                ]
            } else if camera.has_basis() {
                [
                    "vs_hdr_indexed_radiance_basis",
                    "vs_hdr_indexed_radiance_mask_basis",
                ]
            } else {
                ["vs_hdr_indexed_radiance", "vs_hdr_indexed_radiance_mask"]
            };
            (&current.as_ref().unwrap().layout, entries)
        } else {
            (scene, entries)
        };
        let camera_shades = &mut camera_pipelines.shades[usize::from(radiance.is_some())];
        let shade = &mut camera_shades.shades[ao_mode.index()];
        if shade.is_none() {
            *shade = Some(gpu_errors(
                device,
                "creating indexed HDR shade pipelines",
                || {
                    let create = |vertex| {
                        create(
                            scene,
                            vertex,
                            fragment,
                            Some(&self.shade_layout),
                            surface,
                            samples,
                        )
                    };
                    if ao_mode == AoShade::OpaqueDepth {
                        let opaque = create(entries[0]);
                        [opaque.clone(), opaque]
                    } else {
                        entries.map(create)
                    }
                },
            )?);
        }
        let solid = &mut camera_shades.solid_shades[ao_mode.index()];
        if solid.is_none() && frame.draws.iter().copied().any(Draw::is_solid_hdr_material) {
            let fragment = match ao_mode {
                AoShade::Off => "fs_hdr_indexed_solid",
                AoShade::Positions => "fs_hdr_indexed_solid_ao",
                AoShade::OpaqueDepth => "fs_hdr_indexed_solid_ao_depth",
            };
            *solid = Some(gpu_errors(
                device,
                "creating indexed HDR solid shade pipeline",
                || {
                    create(
                        scene,
                        entries[0],
                        fragment,
                        Some(&self.shade_layout),
                        surface,
                        samples,
                    )
                },
            )?);
        }
        let slot = &mut camera_shades.coverage[usize::from(ao)];
        if coverage && slot.is_none() {
            debug_assert!(ao_mode != AoShade::OpaqueDepth);
            *slot = Some(gpu_errors(
                device,
                "creating indexed HDR coverage pipeline",
                || {
                    geometry_pipeline(
                        device,
                        shader,
                        &[
                            Some(scene),
                            Some(&self.shade_layout),
                            surface,
                            Some(material_layout),
                        ],
                        (entries[1], buffers),
                        Some((coverage_fragment(ao), Some(HDR_FORMAT))),
                        Some(AlphaMode::Coverage),
                        samples,
                    )
                },
            )?);
        }
        Ok(())
    }

    pub(super) fn draw_indexed_blends(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        geometry: &IndexedGeometry<'_>,
        draws: &[Draw],
        ao: bool,
        mode: IndexedTransparency,
    ) {
        let Some(blend) = &geometry.blend else { return };
        geometry.bind_mesh(pass);
        pass.set_pipeline(
            self.indexed.blends[usize::from(blend.basis.is_some())][usize::from(ao)]
                [blend_index(mode)]
            .as_ref()
            .unwrap(),
        );
        pass.set_bind_group(0, &self.scene_group, &[]);
        pass.set_vertex_buffer(1, blend.instances.slice(..));
        if let Some(basis) = blend.basis {
            pass.set_vertex_buffer(2, basis.slice(..));
        }
        let mut active = None;
        for run in blend.runs {
            let draw = draws[run.draw_index];
            if active != draw.texture {
                bind_material(pass, geometry, draw);
                active = draw.texture;
            }
            draw_run(pass, draw, run);
        }
    }
}

fn blend_index(mode: IndexedTransparency) -> usize {
    usize::from(mode == IndexedTransparency::Weighted)
}

fn material_buffers(basis: bool) -> &'static [wgpu::VertexBufferLayout<'static>] {
    if basis {
        &INDEXED_BASIS_BUFFERS
    } else {
        &INDEXED_MATERIAL_BUFFERS
    }
}

fn camera_variant(camera: IndexedCamera<'_>) -> usize {
    usize::from(matches!(camera, IndexedCamera::Indirect { .. }))
        + 2 * usize::from(camera.has_basis())
}

impl IndexedLighting {
    pub(super) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        geometry: &IndexedGeometry<'_>,
        draws: &[Draw],
        stage: MaterialPass<'_>,
        mut submission: Option<&mut IndexedShadeSubmission>,
    ) {
        let instances = match stage {
            MaterialPass::Shadow { far } => geometry.shadow(usize::from(far), false),
            MaterialPass::LocalShadow { face, static_seed } => {
                geometry.shadow(2 + face as usize, static_seed)
            }
            MaterialPass::Shade {
                phase: ShadePhase::Composition,
                ..
            } => return,
            MaterialPass::Surface | MaterialPass::Shade { .. } => geometry.camera,
        };
        if matches!(instances, IndexedCamera::Empty) {
            if let Some(submission) = submission {
                submission.record_empty_camera(draws);
            }
            return;
        }
        geometry.bind_mesh(pass);
        let camera = &self.cameras[camera_variant(instances)];
        let radiance = matches!(
            stage,
            MaterialPass::Shade {
                indexed_radiance: true,
                ..
            }
        );
        let shades = &camera.shades[usize::from(radiance)];
        if radiance {
            pass.set_bind_group(0, &camera.radiance_scene.as_ref().unwrap().group, &[]);
        }
        let shadows = &self.shadows[usize::from(instances.has_basis())];
        let pipelines = match stage {
            MaterialPass::Shadow { far } => &shadows[usize::from(far)],
            MaterialPass::LocalShadow { face, .. } => {
                let local = self.local.as_ref().unwrap();
                pass.set_bind_group(0, &local.group, &[face * local.stride]);
                &shadows[2]
            }
            MaterialPass::Surface => &camera.surface,
            MaterialPass::Shade { ao, .. } => &shades.shades[ao.index()],
        };
        match instances {
            IndexedCamera::Indirect { .. } if !radiance => {
                pass.set_bind_group(0, &self.indirect.as_ref().unwrap().group, &[]);
            }
            IndexedCamera::Indirect { .. } => {}
            IndexedCamera::Direct {
                instances, basis, ..
            } => {
                pass.set_vertex_buffer(1, instances.slice(..));
                if let Some(basis) = basis {
                    pass.set_vertex_buffer(2, basis.slice(..));
                }
            }
            IndexedCamera::Empty => unreachable!("checked empty indexed geometry"),
        }
        let pipelines = pipelines.as_ref().expect("prepared indexed HDR pipelines");
        let coverage = match stage {
            MaterialPass::Shade { ao, .. } => shades.coverage[usize::from(ao.enabled())].as_ref(),
            _ => None,
        };
        let solid = match stage {
            MaterialPass::Shade { ao, .. } => shades.solid_shades[ao.index()].as_ref(),
            _ => None,
        };
        let mut last_pipeline = None;
        let mut last_material = None;
        for (range, draw) in draws.iter().copied().enumerate() {
            if draw.alpha == AlphaMode::Blend {
                continue;
            }
            if !instances.has_instances(range) {
                if let Some(submission) = &mut submission {
                    submission.record_range(0);
                }
                continue;
            }
            let masked = &pipelines[usize::from(draw.alpha.is_masked())];
            let pipeline = if draw.is_solid_hdr_material() {
                solid.unwrap_or(masked)
            } else if draw.alpha == AlphaMode::Coverage {
                coverage.unwrap_or(masked)
            } else {
                masked
            };
            if last_pipeline != Some(pipeline) {
                pass.set_pipeline(pipeline);
                last_pipeline = Some(pipeline);
                last_material = None;
                if let Some(submission) = &mut submission {
                    submission.pipeline_binds += 1;
                }
            }
            let material = draw
                .lighting_material_bindings()
                .expect("indexed HDR material");
            if last_material != Some(material) {
                pass.set_bind_group(3, geometry.textures.lighting_material(material), &[]);
                last_material = Some(material);
                if let Some(submission) = &mut submission {
                    submission.material_binds += 1;
                }
            }
            let calls = instances.draw(pass, range, draw.first_vertex, draw.vertex_count);
            if let Some(submission) = &mut submission {
                submission.record_range(calls);
            }
        }
    }
}

pub(super) fn bind_material(
    pass: &mut wgpu::RenderPass<'_>,
    geometry: &IndexedGeometry<'_>,
    draw: Draw,
) {
    let bindings = draw
        .lighting_material_bindings()
        .expect("indexed HDR material");
    pass.set_bind_group(3, geometry.textures.lighting_material(bindings), &[]);
}

impl IndexedScene {
    fn prepare(
        slot: &mut Option<Self>,
        device: &wgpu::Device,
        uniforms: &wgpu::Buffer,
        visibility: VisibilityStorage<'_>,
        radiance: Option<&wgpu::Buffer>,
    ) -> Result<()> {
        if slot.as_ref().is_some_and(|scene| {
            scene.visibility.as_ref().map(|buffers| buffers.each_ref()) == visibility
                && scene.radiance.as_ref() == radiance
        }) {
            return Ok(());
        }
        *slot = Some(gpu_errors(device, "binding indexed HDR scene", || {
            let buffers = [
                Some((0, uniforms)),
                visibility.map(|buffers| (1, buffers[0])),
                visibility.map(|buffers| (2, buffers[1])),
                radiance.map(|buffer| (RADIANCE_BINDING, buffer)),
            ];
            let layout = slot.as_ref().map_or_else(
                || {
                    let storage = wgpu::BufferBindingType::Storage { read_only: true };
                    let entries: Vec<_> = buffers
                        .iter()
                        .flatten()
                        .map(|&(binding, _)| {
                            if binding == 0 {
                                scene_uniform()
                            } else {
                                buffer_binding(
                                    binding,
                                    storage,
                                    wgpu::ShaderStages::VERTEX,
                                    false,
                                    0,
                                )
                            }
                        })
                        .collect();
                    bind_layout(device, "Indexed HDR scene layout", &entries)
                },
                |scene| scene.layout.clone(),
            );
            let entries: Vec<_> = buffers
                .into_iter()
                .flatten()
                .map(|(binding, buffer)| wgpu::BindGroupEntry {
                    binding,
                    resource: buffer.as_entire_binding(),
                })
                .collect();
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Indexed HDR scene"),
                layout: &layout,
                entries: &entries,
            });
            Self {
                layout,
                group,
                visibility: visibility.map(|buffers| buffers.map(Clone::clone)),
                radiance: radiance.cloned(),
            }
        })?);
        Ok(())
    }
}

impl LocalScene {
    fn new(device: &wgpu::Device, uniforms: &wgpu::Buffer) -> Self {
        let size = size_of::<[u32; 4]>();
        let stride = (size as u32).max(device.limits().min_uniform_buffer_offset_alignment);
        let mut data = vec![0; stride as usize * MAX_LOCAL_SHADOW_FACES];
        for (face, chunk) in data.chunks_exact_mut(stride as usize).enumerate() {
            chunk[..size_of::<u32>()].copy_from_slice(bytemuck::bytes_of(&(face as u32)));
        }
        let faces = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Indexed HDR local shadow face indices"),
            contents: &data,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let layout = bind_layout(
            device,
            "Indexed HDR local shadow layout",
            &[
                scene_uniform(),
                buffer_binding(
                    3,
                    wgpu::BufferBindingType::Uniform,
                    wgpu::ShaderStages::VERTEX,
                    true,
                    size,
                ),
            ],
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Indexed HDR local shadow scene"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &faces,
                        offset: 0,
                        size: wgpu::BufferSize::new(size as u64),
                    }),
                },
            ],
        });
        Self {
            layout,
            group,
            stride,
        }
    }
}

pub(super) fn scene_uniform() -> wgpu::BindGroupLayoutEntry {
    buffer_binding(
        0,
        wgpu::BufferBindingType::Uniform,
        wgpu::ShaderStages::VERTEX_FRAGMENT,
        false,
        size_of::<LightingUniforms>(),
    )
}

fn buffer_binding(
    binding: u32,
    ty: wgpu::BufferBindingType,
    visibility: wgpu::ShaderStages,
    has_dynamic_offset: bool,
    size: usize,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset,
            min_binding_size: wgpu::BufferSize::new(size as u64),
        },
        count: None,
    }
}
