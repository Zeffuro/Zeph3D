use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context, Result, ensure};
use rustc_hash::FxHashMap;
use zeph_rhi::{
    Extent, LightingMaterialBindings, OwnedTextureUpload, SAMPLER_BINDING, TEXTURE_BINDING,
    TextureAddressMode, TextureFilter, TextureFormat, TextureHandle, TextureMipFilter,
    TextureSampler, TextureSlots, TextureUpload, TextureUploadStage, texture_upload_plan,
};

use crate::gpu_errors;

mod material;
pub(super) use material::material_runs;

const USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::TEXTURE_BINDING.union(wgpu::TextureUsages::COPY_DST);

type DetailBindings = ([TextureHandle; 3], [TextureSampler; 3]);

pub(super) struct Textures {
    layout: wgpu::BindGroupLayout,
    max_sampler_anisotropy: u16,
    samplers: HashMap<TextureSampler, wgpu::Sampler>,
    bindings: TextureSlots<TextureBinding>,
    variants: HashMap<(TextureHandle, TextureSampler), wgpu::BindGroup>,
    detail_layout: Option<wgpu::BindGroupLayout>,
    details: FxHashMap<DetailBindings, wgpu::BindGroup>,
    lighting_material_layout: Option<wgpu::BindGroupLayout>,
    lighting_materials: FxHashMap<LightingMaterialBindings, wgpu::BindGroup>,
}

struct TextureBinding {
    white: bool,
    view: wgpu::TextureView,
    environment_view: Option<wgpu::TextureView>,
    group: wgpu::BindGroup,
}

pub(super) struct TextureUploader {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

pub(super) struct PendingTextureBinding {
    binding: TextureBinding,
    complete: Arc<AtomicBool>,
}

impl PendingTextureBinding {
    pub(super) fn is_ready(&self) -> bool {
        self.complete.load(Ordering::Acquire)
    }
}

impl TextureUploader {
    pub(super) fn submit(self, upload: OwnedTextureUpload) -> Result<PendingTextureBinding> {
        zeph_profile::scope!("Queue wgpu texture replacement");
        let upload = upload.as_upload();
        validate_upload(upload, self.device.limits().max_texture_dimension_2d)?;
        let (texture, binding) = gpu_errors(&self.device, "creating queued wgpu texture", || {
            create_binding(&self.device, &self.layout, &self.sampler, &upload)
        })?;
        gpu_errors(&self.device, "submitting queued wgpu texture", || {
            queue_sampled_texture_upload(&self.queue, true, || {
                write_mips(&self.queue, &texture, &upload);
            });
        })?;
        let complete = Arc::new(AtomicBool::new(false));
        let completed = complete.clone();
        self.queue
            .on_submitted_work_done(move || completed.store(true, Ordering::Release));
        Ok(PendingTextureBinding { binding, complete })
    }
}

impl Textures {
    pub(super) fn new(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Showcase texture bindings"),
            entries: &[
                image_layout(TEXTURE_BINDING),
                sampler_layout(SAMPLER_BINDING),
            ],
        });
        let default = TextureSampler::default();
        let sampler = device.create_sampler(&sampler_descriptor(default));
        Self {
            layout,
            max_sampler_anisotropy: max_sampler_anisotropy(
                adapter.get_downlevel_capabilities().flags,
            ),
            samplers: HashMap::from([(default, sampler)]),
            bindings: TextureSlots::default(),
            variants: HashMap::new(),
            detail_layout: None,
            details: FxHashMap::default(),
            lighting_material_layout: None,
            lighting_materials: FxHashMap::default(),
        }
    }

    pub(super) fn max_sampler_anisotropy(&self) -> u16 {
        self.max_sampler_anisotropy
    }

    fn effective_sampler(&self, sampler: TextureSampler) -> TextureSampler {
        sampler.with_anisotropy(sampler.anisotropy.min(self.max_sampler_anisotropy))
    }

    pub(super) fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    pub(super) fn get(&self, handle: TextureHandle) -> Result<&wgpu::BindGroup> {
        self.bindings
            .get(handle)
            .map(|texture| &texture.group)
            .context("invalid wgpu texture handle")
    }

    pub(super) fn environment_view(&self, handle: TextureHandle) -> Result<&wgpu::TextureView> {
        self.bindings
            .get(handle)
            .context("invalid wgpu environment texture handle")?
            .environment_view
            .as_ref()
            .context("wgpu environment texture must use RGBA16Float")
    }

    pub(super) fn sampled_view(&self, handle: TextureHandle) -> Result<&wgpu::TextureView> {
        self.bindings
            .get(handle)
            .map(|texture| &texture.view)
            .context("invalid wgpu terrain texture handle")
    }

    pub(super) fn get_sampled(
        &self,
        handle: TextureHandle,
        sampler: TextureSampler,
    ) -> Result<&wgpu::BindGroup> {
        let sampler = self.effective_sampler(sampler);
        if sampler == TextureSampler::default() {
            return self.get(handle);
        }
        self.variants
            .get(&(handle, sampler))
            .context("unprepared wgpu texture bindings")
    }

    pub(super) fn unload(&mut self, handle: TextureHandle) -> Result<()> {
        self.bindings
            .remove(handle)
            .context("invalid wgpu texture handle")?;
        self.variants.retain(|(texture, _), _| *texture != handle);
        self.details
            .retain(|(handles, _), _| !handles.contains(&handle));
        self.lighting_materials
            .retain(|(handles, _), _| !handles.contains(&handle));
        Ok(())
    }

    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        handle: TextureHandle,
        sampler: TextureSampler,
    ) -> Result<()> {
        let sampler = self.effective_sampler(sampler);
        if sampler == TextureSampler::default() {
            return Ok(());
        }
        if let Entry::Vacant(slot) = self.variants.entry((handle, sampler)) {
            let texture = self
                .bindings
                .get(handle)
                .context("invalid wgpu texture handle")?;
            let sampler = prepare_sampler(device, &mut self.samplers, sampler)?;
            let group = gpu_errors(device, "creating wgpu sampled texture bindings", || {
                texture_group(device, &self.layout, &texture.view, sampler)
            })?;
            slot.insert(group);
        }
        Ok(())
    }

    pub(super) fn detail_layout(
        &mut self,
        device: &wgpu::Device,
    ) -> Result<&wgpu::BindGroupLayout> {
        if self.detail_layout.is_none() {
            self.detail_layout = Some(gpu_errors(
                device,
                "creating wgpu material detail layout",
                || {
                    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("Showcase material detail bindings"),
                        entries: &[
                            image_layout(0),
                            sampler_layout(1),
                            image_layout(2),
                            image_layout(3),
                            sampler_layout(4),
                            sampler_layout(5),
                        ],
                    })
                },
            )?);
        }
        Ok(self
            .detail_layout
            .as_ref()
            .expect("prepared wgpu material detail layout"))
    }

    pub(super) fn prepare_detail(
        &mut self,
        device: &wgpu::Device,
        bindings: DetailBindings,
    ) -> Result<()> {
        let (handles, samplers) = bindings;
        let bindings = (
            handles,
            samplers.map(|sampler| self.effective_sampler(sampler)),
        );
        if let Entry::Vacant(slot) = self.details.entry(bindings) {
            let (handles, samplers) = bindings;
            let [normal, occlusion, emissive] = handles.map(|handle| {
                &self
                    .bindings
                    .get(handle)
                    .expect("draw texture handle was validated")
                    .view
            });
            for sampler in samplers {
                prepare_sampler(device, &mut self.samplers, sampler)?;
            }
            let [normal_sampler, occlusion_sampler, emissive_sampler] =
                samplers.map(|sampler| &self.samplers[&sampler]);
            let layout = self
                .detail_layout
                .as_ref()
                .expect("prepared wgpu material detail layout");
            let group = gpu_errors(device, "creating wgpu material detail bindings", || {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Showcase material detail textures"),
                    layout,
                    entries: &[
                        image_binding(0, normal),
                        sampler_binding(1, normal_sampler),
                        image_binding(2, occlusion),
                        image_binding(3, emissive),
                        sampler_binding(4, occlusion_sampler),
                        sampler_binding(5, emissive_sampler),
                    ],
                })
            })?;
            slot.insert(group);
        }
        Ok(())
    }

    pub(super) fn detail(&self, bindings: DetailBindings) -> &wgpu::BindGroup {
        let (handles, samplers) = bindings;
        let bindings = (
            handles,
            samplers.map(|sampler| self.effective_sampler(sampler)),
        );
        self.details
            .get(&bindings)
            .expect("prepared wgpu material detail bindings")
    }

    pub(super) fn lighting_material_layout(
        &mut self,
        device: &wgpu::Device,
    ) -> Result<&wgpu::BindGroupLayout> {
        if self.lighting_material_layout.is_none() {
            self.lighting_material_layout = Some(gpu_errors(
                device,
                "creating wgpu HDR material layout",
                || {
                    let entries: [_; 11] = std::array::from_fn(|binding| {
                        let binding = binding as u32;
                        if binding == 10 {
                            return wgpu::BindGroupLayoutEntry {
                                binding,
                                visibility: wgpu::ShaderStages::FRAGMENT,
                                ty: wgpu::BindingType::Buffer {
                                    ty: wgpu::BufferBindingType::Uniform,
                                    has_dynamic_offset: false,
                                    min_binding_size: None,
                                },
                                count: None,
                            };
                        }
                        if binding.is_multiple_of(2) {
                            image_layout(binding)
                        } else {
                            sampler_layout(binding)
                        }
                    });
                    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                        label: Some("HDR material bindings"),
                        entries: &entries,
                    })
                },
            )?);
        }
        Ok(self
            .lighting_material_layout
            .as_ref()
            .expect("prepared wgpu HDR material layout"))
    }

    pub(super) fn prepare_lighting_material(
        &mut self,
        device: &wgpu::Device,
        bindings: LightingMaterialBindings,
    ) -> Result<()> {
        let (handles, samplers) = bindings;
        let bindings = (
            handles,
            samplers.map(|sampler| self.effective_sampler(sampler)),
        );
        if let Entry::Vacant(slot) = self.lighting_materials.entry(bindings) {
            let (handles, samplers) = bindings;
            let views = handles.map(|handle| {
                &self
                    .bindings
                    .get(handle)
                    .expect("draw texture handle was validated")
                    .view
            });
            for sampler in samplers {
                prepare_sampler(device, &mut self.samplers, sampler)?;
            }
            let layout = self
                .lighting_material_layout
                .as_ref()
                .expect("prepared wgpu HDR material layout");
            let group = gpu_errors(device, "creating wgpu HDR material bindings", || {
                use wgpu::util::DeviceExt;
                let mut flags =
                    u32::from(views[2].texture().format() == wgpu::TextureFormat::Bc5RgUnorm);
                if std::env::var_os("ZEPH_REFERENCE_SHADING").is_none() {
                    for (i, h) in handles.into_iter().enumerate() {
                        if self.bindings.get(h).unwrap().white {
                            flags |= 2 << i;
                        }
                    }
                    flags |= 64;
                }
                let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("HDR material channels"),
                    contents: bytemuck::cast_slice(&[flags, 0, 0, 0]),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let entries: [_; 11] = std::array::from_fn(|binding| {
                    if binding == 10 {
                        return wgpu::BindGroupEntry {
                            binding: 10,
                            resource: params.as_entire_binding(),
                        };
                    }
                    let role = binding / 2;
                    if binding.is_multiple_of(2) {
                        image_binding(binding as u32, views[role])
                    } else {
                        sampler_binding(binding as u32, &self.samplers[&samplers[role]])
                    }
                });
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("HDR material textures"),
                    layout,
                    entries: &entries,
                })
            })?;
            slot.insert(group);
        }
        Ok(())
    }

    pub(super) fn lighting_material(&self, bindings: LightingMaterialBindings) -> &wgpu::BindGroup {
        let (handles, samplers) = bindings;
        let bindings = (
            handles,
            samplers.map(|sampler| self.effective_sampler(sampler)),
        );
        self.lighting_materials
            .get(&bindings)
            .expect("prepared wgpu HDR material bindings")
    }

    pub(super) fn uploader(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> TextureUploader {
        TextureUploader {
            device: device.clone(),
            queue: queue.clone(),
            layout: self.layout.clone(),
            sampler: self.samplers[&TextureSampler::default()].clone(),
        }
    }

    pub(super) fn publish_upload(&mut self, pending: PendingTextureBinding) -> TextureHandle {
        debug_assert!(pending.is_ready());
        self.bindings.insert(pending.binding)
    }

    pub(super) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uploads: &[TextureUpload<'_>],
    ) -> Result<Vec<TextureHandle>> {
        if uploads.is_empty() {
            return Ok(Vec::new());
        }
        let limit = device.limits().max_texture_dimension_2d;
        for upload in uploads {
            validate_upload(*upload, limit)?;
        }

        let bindings: Vec<_> = gpu_errors(device, "creating wgpu texture batch", || {
            uploads
                .iter()
                .map(|upload| {
                    create_binding(
                        device,
                        &self.layout,
                        &self.samplers[&TextureSampler::default()],
                        upload,
                    )
                })
                .collect()
        })?;
        gpu_errors(device, "uploading wgpu texture batch", || {
            queue_sampled_texture_upload(queue, true, || {
                for ((texture, _), upload) in bindings.iter().zip(uploads) {
                    write_mips(queue, texture, upload);
                }
            });
        })?;
        Ok(bindings
            .into_iter()
            .map(|(_, binding)| self.bindings.insert(binding))
            .collect())
    }
}

fn validate_upload(upload: TextureUpload<'_>, limit: u32) -> Result<()> {
    upload.validate()?;
    let Extent { width, height } = upload.extent;
    ensure!(
        width <= limit && height <= limit,
        "wgpu texture extent {width}x{height} exceeds the device limit of {limit}"
    );
    Ok(())
}

fn create_binding(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    upload: &TextureUpload<'_>,
) -> (wgpu::Texture, TextureBinding) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Showcase sampled texture"),
        size: extent_2d(upload.extent),
        mip_level_count: upload.mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: native_format(upload.format),
        usage: USAGE,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let environment_view = (upload.format == TextureFormat::Rgba16Float).then(|| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        })
    });
    let group = texture_group(device, layout, &view, sampler);
    (
        texture,
        TextureBinding {
            white: matches!(
                upload.format,
                TextureFormat::Rgba8Unorm | TextureFormat::Rgba8Srgb
            ) && upload.mips[0].as_slice() == [255; 4],
            view,
            environment_view,
            group,
        },
    )
}

fn write_mips(queue: &wgpu::Queue, texture: &wgpu::Texture, upload: &TextureUpload<'_>) {
    for (level, data) in upload.mips.iter().enumerate() {
        let (size, layout) = mip_copy(upload.mip_extent(level), upload.format);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            layout,
            size,
        );
    }
}

pub(crate) fn queue_sampled_texture_upload(
    queue: &wgpu::Queue,
    submit_now: bool,
    mut write_mips: impl FnMut(),
) {
    for (stage, _) in texture_upload_plan().steps() {
        match stage {
            TextureUploadStage::Copy => write_mips(),
            // Deferred writes run before commands in the first render submission.
            TextureUploadStage::Sampled if submit_now => {
                queue.submit([]);
            }
            TextureUploadStage::Sampled => {}
        }
    }
}

fn max_sampler_anisotropy(flags: wgpu::DownlevelFlags) -> u16 {
    if flags.contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING) {
        16
    } else {
        1
    }
}

fn prepare_sampler<'a>(
    device: &wgpu::Device,
    samplers: &'a mut HashMap<TextureSampler, wgpu::Sampler>,
    state: TextureSampler,
) -> Result<&'a wgpu::Sampler> {
    Ok(match samplers.entry(state) {
        Entry::Occupied(slot) => slot.into_mut(),
        Entry::Vacant(slot) => {
            let sampler = gpu_errors(device, "creating wgpu texture sampler", || {
                device.create_sampler(&sampler_descriptor(state))
            })?;
            slot.insert(sampler)
        }
    })
}

fn sampler_descriptor(state: TextureSampler) -> wgpu::SamplerDescriptor<'static> {
    let address_mode = |mode| match mode {
        TextureAddressMode::ClampToEdge => wgpu::AddressMode::ClampToEdge,
        TextureAddressMode::Repeat => wgpu::AddressMode::Repeat,
        TextureAddressMode::MirrorRepeat => wgpu::AddressMode::MirrorRepeat,
    };
    let filter_mode = |mode| match mode {
        TextureFilter::Nearest => wgpu::FilterMode::Nearest,
        TextureFilter::Linear => wgpu::FilterMode::Linear,
    };
    let mut descriptor = wgpu::SamplerDescriptor {
        label: Some("Showcase texture sampler"),
        address_mode_u: address_mode(state.address_u),
        address_mode_v: address_mode(state.address_v),
        mag_filter: filter_mode(state.mag_filter),
        min_filter: filter_mode(state.min_filter),
        anisotropy_clamp: state.anisotropy,
        mipmap_filter: match state.mip_filter {
            TextureMipFilter::None | TextureMipFilter::Nearest => wgpu::MipmapFilterMode::Nearest,
            TextureMipFilter::Linear => wgpu::MipmapFilterMode::Linear,
        },
        ..Default::default()
    };
    if state.mip_filter == TextureMipFilter::None {
        // A positive clamp preserves minification while nearest mip selection rounds to level zero.
        descriptor.lod_max_clamp = 0.25;
    }
    descriptor
}

fn texture_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Showcase sampled texture bindings"),
        layout,
        entries: &[
            image_binding(TEXTURE_BINDING, view),
            sampler_binding(SAMPLER_BINDING, sampler),
        ],
    })
}

fn image_layout(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_layout(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn image_binding(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

fn sampler_binding(binding: u32, sampler: &wgpu::Sampler) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::Sampler(sampler),
    }
}

pub(super) fn supported(
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    format: TextureFormat,
) -> bool {
    let format = native_format(format);
    if !device.features().contains(format.required_features()) {
        return false;
    }
    let features = adapter.get_texture_format_features(format);
    features.allowed_usages.contains(USAGE)
        && features
            .flags
            .contains(wgpu::TextureFormatFeatureFlags::FILTERABLE)
}

fn native_format(format: TextureFormat) -> wgpu::TextureFormat {
    match format {
        TextureFormat::Rgba8Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
        TextureFormat::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        TextureFormat::Bc1Srgb => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
        TextureFormat::Bc4Unorm => wgpu::TextureFormat::Bc4RUnorm,
        TextureFormat::Bc5Unorm => wgpu::TextureFormat::Bc5RgUnorm,
        TextureFormat::Bc7Srgb => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
        TextureFormat::Bc7Unorm => wgpu::TextureFormat::Bc7RgbaUnorm,
        TextureFormat::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
    }
}

fn extent_2d(extent: Extent) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: extent.width,
        height: extent.height,
        depth_or_array_layers: 1,
    }
}

fn mip_copy(
    extent: Extent,
    format: TextureFormat,
) -> (wgpu::Extent3d, wgpu::TexelCopyBufferLayout) {
    let size = extent_2d(extent).physical_size(native_format(format));
    let block = format.block_extent();
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(size.width / block * format.block_size()),
        rows_per_image: Some(size.height / block),
    };
    (size, layout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anisotropy_limit_follows_downlevel_support() {
        assert_eq!(max_sampler_anisotropy(wgpu::DownlevelFlags::empty()), 1);
        assert_eq!(
            max_sampler_anisotropy(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING),
            16
        );
    }

    #[test]
    fn compressed_mips_copy_whole_blocks_with_tight_pitch() {
        for (logical, padded, row_bytes, block_rows) in [
            ((12, 4), (12, 4), 48, 1),
            ((6, 2), (8, 4), 32, 1),
            ((3, 1), (4, 4), 16, 1),
            ((1, 1), (4, 4), 16, 1),
        ] {
            let extent = Extent {
                width: logical.0,
                height: logical.1,
            };
            let (size, layout) = mip_copy(extent, TextureFormat::Bc7Srgb);
            assert_eq!(
                size,
                extent_2d(Extent {
                    width: padded.0,
                    height: padded.1
                })
            );
            assert_eq!(layout.bytes_per_row, Some(row_bytes));
            assert_eq!(layout.rows_per_image, Some(block_rows));
            for format in [
                TextureFormat::Bc1Srgb,
                TextureFormat::Bc4Unorm,
                TextureFormat::Bc5Unorm,
            ] {
                let (actual_size, actual) = mip_copy(extent, format);
                assert_eq!(actual_size, size);
                let pitch = if format == TextureFormat::Bc5Unorm {
                    row_bytes
                } else {
                    row_bytes / 2
                };
                assert_eq!(actual.bytes_per_row, Some(pitch));
                assert_eq!(actual.rows_per_image, Some(block_rows));
            }
        }
    }

    #[test]
    fn rgba_mips_preserve_unaligned_logical_dimensions() {
        let extent = Extent {
            width: 3,
            height: 7,
        };
        let (size, layout) = mip_copy(extent, TextureFormat::Rgba8Unorm);
        assert_eq!(size, extent_2d(extent));
        assert_eq!(layout.bytes_per_row, Some(12));
        assert_eq!(layout.rows_per_image, Some(7));
    }
}
