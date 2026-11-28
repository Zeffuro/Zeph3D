use std::{
    collections::{HashMap, hash_map::Entry},
    rc::Rc,
};

use anyhow::{Context, Result};
use ash::vk;
use zeph_rhi::{Draw, DrawTexture, SAMPLER_BINDING, TextureHandle, TextureSampler, TextureSlots};

use crate::{
    context::Gpu,
    texture::{Texture, TextureBindings, TextureSet},
};

const IMAGE_BINDINGS: [u32; 3] = [0, 2, 3];
const SAMPLER_BINDINGS: [u32; 3] = [SAMPLER_BINDING, 4, 5];
pub(crate) const RETAINED_SETS: usize = 128;
type SampledTexture = (TextureHandle, TextureSampler);

pub(crate) fn create_detail_layout(gpu: &Gpu) -> Result<vk::DescriptorSetLayout> {
    create_sampled_layout(gpu, IMAGE_BINDINGS, SAMPLER_BINDINGS)
        .context("create Vulkan material detail layout")
}

pub(crate) fn create_sampled_layout<const N: usize>(
    gpu: &Gpu,
    image_bindings: [u32; N],
    sampler_bindings: [u32; N],
) -> Result<vk::DescriptorSetLayout> {
    let binding = vk::DescriptorSetLayoutBinding::default()
        .descriptor_count(1)
        .stage_flags(vk::ShaderStageFlags::FRAGMENT);
    let images = image_bindings.map(|slot| {
        binding
            .binding(slot)
            .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
    });
    let samplers = sampler_bindings.map(|slot| {
        binding
            .binding(slot)
            .descriptor_type(vk::DescriptorType::SAMPLER)
    });
    let bindings = [images, samplers];
    let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(bindings.as_flattened());
    unsafe { gpu.device.create_descriptor_set_layout(&info, None) }
        .context("create Vulkan sampled texture layout")
}

#[derive(Default)]
pub(crate) struct DrawDescriptors {
    sampled: HashMap<SampledTexture, CachedSet>,
    details: HashMap<[SampledTexture; 3], CachedSet>,
    prepared: Vec<[vk::DescriptorSet; 3]>,
    frame: u64,
}

impl DrawDescriptors {
    pub fn prepare(
        &mut self,
        gpu: &Rc<Gpu>,
        bindings: &mut TextureBindings,
        slots: &TextureSlots<Texture>,
        draws: &[Draw],
    ) -> Result<()> {
        self.prepare_draws(gpu, bindings, slots, draws.iter().copied())
    }

    pub fn prepare_filtered_overlays(
        &mut self,
        gpu: &Rc<Gpu>,
        bindings: &mut TextureBindings,
        slots: &TextureSlots<Texture>,
        draws: &[Draw],
    ) -> Result<()> {
        let overlays = draws
            .iter()
            .copied()
            .filter(|draw| draw.is_hdr_overlay() && draw.filtered_overlay_texture().is_some());
        self.prepare_draws(gpu, bindings, slots, overlays)
    }

    fn prepare_draws(
        &mut self,
        gpu: &Rc<Gpu>,
        bindings: &mut TextureBindings,
        slots: &TextureSlots<Texture>,
        draws: impl Iterator<Item = Draw>,
    ) -> Result<()> {
        self.frame = self.frame.wrapping_add(1);
        self.prepared.clear();
        let empty = vk::DescriptorSet::null();
        for (draw, texture) in draws.filter_map(|draw| draw.raster_texture().map(|t| (draw, t))) {
            let descriptors = match texture {
                DrawTexture::WorldGuide | DrawTexture::WorldSprite(_) => continue,
                DrawTexture::ScreenOverlay(_) | DrawTexture::FilteredScreenOverlay(_) => {
                    unreachable!("screen overlay raster texture")
                }
                DrawTexture::SolidMaterial { .. } => unreachable!("indexed HDR material"),
                DrawTexture::Sprite(handle) => [
                    self.sampled_set(gpu, bindings, slots, (handle, draw.sprite_sampler()))?,
                    empty,
                    empty,
                ],
                DrawTexture::Material {
                    base_color,
                    metallic_roughness,
                    samplers: [base_sampler, metal_sampler],
                    ..
                } => [
                    self.sampled_set(gpu, bindings, slots, (base_color, base_sampler))?,
                    self.sampled_set(gpu, bindings, slots, (metallic_roughness, metal_sampler))?,
                    empty,
                ],
                DrawTexture::DetailedMaterial {
                    base_color,
                    metallic_roughness,
                    normal,
                    occlusion,
                    emissive,
                    samplers:
                        [
                            base_sampler,
                            metal_sampler,
                            normal_sampler,
                            occlusion_sampler,
                            emissive_sampler,
                        ],
                    ..
                } => [
                    self.sampled_set(gpu, bindings, slots, (base_color, base_sampler))?,
                    self.sampled_set(gpu, bindings, slots, (metallic_roughness, metal_sampler))?,
                    self.detail_set(
                        gpu,
                        bindings,
                        slots,
                        [
                            (normal, normal_sampler),
                            (occlusion, occlusion_sampler),
                            (emissive, emissive_sampler),
                        ],
                    )?,
                ],
            };
            self.prepared.push(descriptors);
        }
        // The previous submission is retired and every set for this frame must stay live.
        if self.sampled.len() > RETAINED_SETS {
            self.sampled.retain(|_, set| set.frame == self.frame);
        }
        if self.details.len() > RETAINED_SETS {
            self.details.retain(|_, set| set.frame == self.frame);
        }
        Ok(())
    }

    fn sampled_set(
        &mut self,
        gpu: &Rc<Gpu>,
        bindings: &mut TextureBindings,
        slots: &TextureSlots<Texture>,
        key: SampledTexture,
    ) -> Result<vk::DescriptorSet> {
        let key = (key.0, bindings.effective_sampler(key.1));
        let texture = uploaded(slots, key.0);
        if key.1 == TextureSampler::default() {
            return Ok(texture.descriptor());
        }
        let cached = match self.sampled.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let sampler = bindings.sampler(key.1)?;
                let set = TextureSet::single(gpu.clone(), bindings.layout, texture.view, sampler)?;
                entry.insert(CachedSet {
                    set,
                    frame: self.frame,
                })
            }
        };
        cached.frame = self.frame;
        Ok(cached.set.handle)
    }

    fn detail_set(
        &mut self,
        gpu: &Rc<Gpu>,
        bindings: &mut TextureBindings,
        slots: &TextureSlots<Texture>,
        key: [SampledTexture; 3],
    ) -> Result<vk::DescriptorSet> {
        let key = key.map(|(handle, sampler)| (handle, bindings.effective_sampler(sampler)));
        let cached = match self.details.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let views = key.map(|(handle, _)| uploaded(slots, handle).view);
                let [normal, occlusion, emissive] = key.map(|(_, sampler)| sampler);
                let samplers = [
                    bindings.sampler(normal)?,
                    bindings.sampler(occlusion)?,
                    bindings.sampler(emissive)?,
                ];
                let set = create_sampled_set(
                    gpu.clone(),
                    bindings.detail_layout,
                    views,
                    samplers,
                    IMAGE_BINDINGS,
                    SAMPLER_BINDINGS,
                )?;
                entry.insert(CachedSet {
                    set,
                    frame: self.frame,
                })
            }
        };
        cached.frame = self.frame;
        Ok(cached.set.handle)
    }

    pub fn prepared(&self) -> impl Iterator<Item = [vk::DescriptorSet; 3]> {
        self.prepared_sets().iter().copied()
    }

    pub fn prepared_sets(&self) -> &[[vk::DescriptorSet; 3]] {
        &self.prepared
    }

    pub fn remove(&mut self, texture: TextureHandle) {
        self.prepared.clear();
        self.sampled.retain(|&(handle, _), _| handle != texture);
        self.details
            .retain(|textures, _| textures.iter().all(|&(handle, _)| handle != texture));
    }

    #[cfg(test)]
    pub fn detail_count(&self) -> usize {
        self.details.len()
    }

    #[cfg(test)]
    pub fn sampled_count(&self) -> usize {
        self.sampled.len()
    }
}

fn uploaded(slots: &TextureSlots<Texture>, handle: TextureHandle) -> &Texture {
    slots
        .get(handle)
        .expect("draw texture handle was validated")
}

pub(crate) struct CachedSet {
    pub set: TextureSet,
    pub frame: u64,
}

pub(crate) fn create_sampled_set<const N: usize>(
    gpu: Rc<Gpu>,
    layout: vk::DescriptorSetLayout,
    views: [vk::ImageView; N],
    samplers: [vk::Sampler; N],
    image_bindings: [u32; N],
    sampler_bindings: [u32; N],
) -> Result<TextureSet> {
    let set = TextureSet::new(gpu.clone(), layout, N as u32)?;
    let images = views.map(|view| {
        vk::DescriptorImageInfo::default()
            .image_view(view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
    });
    let samplers = samplers.map(|sampler| vk::DescriptorImageInfo::default().sampler(sampler));
    let write = vk::WriteDescriptorSet::default().dst_set(set.handle);
    let image_writes: [_; N] = std::array::from_fn(|index| {
        write
            .dst_binding(image_bindings[index])
            .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
            .image_info(&images[index..=index])
    });
    let sampler_writes = std::array::from_fn(|index| {
        write
            .dst_binding(sampler_bindings[index])
            .descriptor_type(vk::DescriptorType::SAMPLER)
            .image_info(&samplers[index..=index])
    });
    let writes = [image_writes, sampler_writes];
    unsafe {
        gpu.device
            .update_descriptor_sets(writes.as_flattened(), &[])
    };
    Ok(set)
}
