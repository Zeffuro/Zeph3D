use anyhow::Result;
use wgpu::util::DeviceExt;
use zeph_rhi::{
    AlphaMode, Draw, Frame, IndexedTransparency, LightingUniforms, MAX_LOCAL_SHADOW_FACES,
};

use super::{
    AoShade, HDR_FORMAT, Lighting, MaterialPass, ShadePhase, bind_layout,
    materials::coverage_fragment,
    pipeline::{geometry_pipeline, geometry_pipeline_targets},
};
use crate::{
    gpu_errors,
    visibility::{
        IndexedCamera, IndexedGeometry, IndexedShadeSubmission, MaterialPacking, draw_run,
    },
    weighted,
};

mod draw;
mod prepass;
mod shading;

type Pipelines = [wgpu::RenderPipeline; 2];
type VisibilityStorage<'a> = Option<[&'a wgpu::Buffer; 2]>;
pub(super) const RADIANCE_BINDING: u32 = 4;

#[derive(Default)]
pub(super) struct IndexedLighting {
    pub(super) packing: MaterialPacking,
    compact_ao: bool,
    depth_first: bool,
    compact_shadows: bool,
    affine_draws: Vec<bool>,
    shading: shading::Cache,
    indirect: Option<IndexedScene>,
    local: Option<LocalScene>,
    shadows: [[Option<Pipelines>; 3]; 2],
    cameras: [CameraPipelines; 4],
}

#[derive(Default)]
struct CameraPipelines {
    prepass: [[Option<wgpu::RenderPipeline>; 3]; 2],
    radiance_scene: Option<IndexedScene>,
    surface: Option<Pipelines>,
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
        (camera, radiance, packing, compact_shadows): (
            IndexedCamera<'_>,
            Option<&wgpu::Buffer>,
            MaterialPacking,
            bool,
        ),
        blend: Option<IndexedTransparency>,
    ) -> Result<()> {
        let lighting = frame.lighting.expect("validated indexed HDR frame");
        let indexed = &mut self.indexed;
        let compact_ao = if uses_surface {
            self.ao_inverse.is_some()
        } else {
            indexed.compact_ao
        };
        if indexed.compact_ao != compact_ao && indexed.shading.initialized() {
            // Retain pipelines across diagnostic views without pinning old instance buffers.
            indexed.indirect = None;
            let other = self.alternate_ao.get_or_insert_with(Default::default);
            std::mem::swap(indexed, other);
            self.indexed_motion = None;
        }
        if indexed.packing != packing || indexed.compact_ao != compact_ao {
            *indexed = IndexedLighting {
                packing,
                compact_ao,
                ..Default::default()
            };
            self.indexed_motion = None;
        }
        let layout = packing.layout();
        let vertex_buffers = layout.buffers();
        let material_buffers = |basis: bool| &vertex_buffers[..if basis { 3 } else { 2 }];
        let shading = indexed.shading.prepare(
            device,
            &lighting,
            self.screen_scale,
            compact_ao,
            self.ray_shadows.is_some(),
            self.material_decals.is_some(),
        )?;
        let shader = &shading.shader;
        let surface = lighting.uses_ao().then(|| self.surface.as_deref().unwrap());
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
                &mut shading.blends[usize::from(uses_basis)][usize::from(ao)][blend_index(mode)];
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
        if indexed.compact_shadows != compact_shadows {
            indexed.shadows = Default::default();
            for camera in &mut indexed.cameras {
                camera.prepass = Default::default();
            }
            indexed.compact_shadows = compact_shadows;
        }
        let mut shadow_buffers = vertex_buffers.clone();
        if compact_shadows {
            const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
                wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4];
            shadow_buffers[0] = wgpu::VertexBufferLayout {
                array_stride: 32,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &ATTRIBUTES,
            };
        }
        let shadow_entries = [
            (
                ["vs_compact_shadow", "vs_compact_shadow_basis"],
                ["vs_hdr_indexed_shadow", "vs_hdr_indexed_shadow_basis"],
                Some(&self.scene_layout),
            ),
            (
                ["vs_compact_shadow_far", "vs_compact_shadow_far_basis"],
                [
                    "vs_hdr_indexed_shadow_far",
                    "vs_hdr_indexed_shadow_far_basis",
                ],
                lighting
                    .uses_cascaded_shadows()
                    .then_some(&self.scene_layout),
            ),
            (
                ["vs_compact_local_shadow", "vs_compact_local_shadow_basis"],
                [
                    "vs_hdr_indexed_local_shadow",
                    "vs_hdr_indexed_local_shadow_basis",
                ],
                indexed.local.as_ref().map(|local| &local.layout),
            ),
        ];
        for variant in 0..=usize::from(uses_basis) {
            let buffers = &shadow_buffers[..if variant != 0 { 3 } else { 2 }];
            for (slot, (compact, original, layout)) in
                indexed.shadows[variant].iter_mut().zip(shadow_entries)
            {
                if let Some(layout) = layout
                    && slot.is_none()
                {
                    let entries = if compact_shadows { compact } else { original };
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
        indexed.affine_draws.clear();
        if uses_basis {
            let batch = frame.visibility.unwrap();
            draw::classify(
                &mut indexed.affine_draws,
                batch.mesh().unwrap().draw_group_ends(),
                batch.resident_instances().unwrap(),
            );
        }
        let indirect = storage.is_some();
        let prepared = camera.has_basis() && crate::visibility::prepared_normals(device);
        let mut vertex_buffers = vertex_buffers;
        if prepared {
            vertex_buffers[2] = crate::visibility::HDR_BASIS;
        }
        // Camera instances can use a longer stride than the shadow pass.
        shadow_buffers[2] = vertex_buffers[2].clone();
        let compact_depth = compact_shadows && !indirect;
        indexed.depth_first =
            prepass::enabled(self.targets.extent, samples, ao_mode, compact_depth);
        let split = camera.has_basis() && indexed.affine_draws.contains(&false);
        for variant in [Some(camera_variant(camera)), split.then_some(0)]
            .into_iter()
            .flatten()
        {
            let camera_pipelines = &mut indexed.cameras[variant];
            let mut slot_buffers = [vertex_buffers[0].clone(), vertex_buffers[1].clone()];
            let (scene, entries, buffers) = if camera.slot_stream().is_some() {
                // Counted DX12 draws apply firstInstance to vertex fetch, but not to the shader builtin.
                slot_buffers[1] = wgpu::VertexBufferLayout {
                    array_stride: 4,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![9 => Uint32],
                };
                (
                    &indexed.indirect.as_ref().unwrap().layout,
                    ["vs_hdr_slot", "vs_hdr_slot_mask"],
                    &slot_buffers[..],
                )
            } else if indirect {
                (
                    &indexed.indirect.as_ref().unwrap().layout,
                    ["vs_hdr_indexed_indirect", "vs_hdr_indexed_indirect_mask"],
                    &vertex_buffers[..1],
                )
            } else if variant == 2 && prepared {
                (
                    &self.scene_layout,
                    ["vs_hdr_indexed_prepared", "vs_hdr_indexed_prepared_mask"],
                    &vertex_buffers[..],
                )
            } else if variant == 2 {
                (
                    &self.scene_layout,
                    ["vs_hdr_indexed_material_basis", "vs_hdr_indexed_mask_basis"],
                    &vertex_buffers[..],
                )
            } else {
                (
                    &self.scene_layout,
                    ["vs_hdr_indexed_material", "vs_hdr_indexed_mask"],
                    &vertex_buffers[..2],
                )
            };
            let depth_vertex = if compact_depth {
                if variant == 2 {
                    ("vs_compact_depth_basis", &shadow_buffers[..])
                } else {
                    ("vs_compact_depth", &shadow_buffers[..2])
                }
            } else {
                (entries[0], buffers)
            };
            let create = |scene, vertex, fragment, shade, surface, samples| {
                let (fragment, format) = if compact_ao && fragment == "fs_hdr_surface" {
                    (
                        "fs_hdr_surface_depth",
                        super::surface::position_format(true),
                    )
                } else {
                    (fragment, HDR_FORMAT)
                };
                geometry_pipeline(
                    device,
                    shader,
                    &[Some(scene), shade, surface, Some(material_layout)],
                    vertex,
                    Some((fragment, Some(format))),
                    Some(AlphaMode::Opaque),
                    samples,
                )
            };
            if uses_surface && camera_pipelines.surface.is_none() {
                camera_pipelines.surface = Some(gpu_errors(
                    device,
                    "creating indexed HDR surface fill pipelines",
                    || {
                        entries.map(|vertex| {
                            create(scene, (vertex, buffers), "fs_hdr_surface", None, None, 1)
                        })
                    },
                )?);
            }
            let radiance = radiance.filter(|_| !matches!(camera, IndexedCamera::Empty));
            let (scene, entries) = if let Some(buffer) = radiance {
                let current = &mut camera_pipelines.radiance_scene;
                IndexedScene::prepare(current, device, &self.uniforms, storage, Some(buffer))?;
                let entries = if camera.slot_stream().is_some() {
                    ["vs_hdr_slot_radiance", "vs_hdr_slot_radiance_mask"]
                } else if indirect {
                    [
                        "vs_hdr_indexed_indirect_radiance",
                        "vs_hdr_indexed_indirect_radiance_mask",
                    ]
                } else if variant == 2 {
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
            let lane = usize::from(radiance.is_some());
            let camera_shades = &mut shading.cameras[variant][lane];
            let prepass = &mut camera_pipelines.prepass[lane][ao_mode.index()];
            if indexed.depth_first && prepass.is_none() {
                *prepass = Some(gpu_errors(
                    device,
                    "creating indexed opaque depth pipeline",
                    || {
                        create(
                            scene,
                            depth_vertex,
                            "fs_hdr_opaque_depth",
                            Some(&self.shade_layout),
                            surface,
                            samples,
                        )
                    },
                )?);
            }
            // Blends use separate pipelines because the AO buffer describes opaque receivers.
            let fragment = if ao_mode == AoShade::Positions {
                "fs_hdr_indexed_opaque_ao"
            } else {
                fragment
            };
            let shade = &mut camera_shades.shades[ao_mode.index()];
            if shade.is_none() {
                *shade = Some(gpu_errors(
                    device,
                    "creating indexed HDR shade pipelines",
                    || {
                        let create = |vertex| {
                            create(
                                scene,
                                (vertex, buffers),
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
                            (entries[0], buffers),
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
            self.indexed.shading.active().blends[usize::from(blend.basis.is_some())]
                [usize::from(ao)][blend_index(mode)]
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

fn camera_variant(camera: IndexedCamera<'_>) -> usize {
    if camera.slot_stream().is_some() {
        return 3;
    }
    usize::from(matches!(camera, IndexedCamera::Indirect { .. }))
        + 2 * usize::from(camera.has_basis())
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
