use std::collections::{BTreeMap, HashMap, btree_map::Entry};

use anyhow::{Context, Result, ensure};
use glam::Vec4;
use gltf::{
    material::AlphaMode,
    texture::{Info, MagFilter, MinFilter, Sampler, WrappingMode},
};
use zeph_asset::{
    Asset, AssetId, AssetKind, Dependency, DependencyKind, ImportedAlphaMode, ImportedMagFilter,
    ImportedMaterial, ImportedMinFilter, ImportedSampler, ImportedWrap, MAX_FILE_BYTES,
    MeshMaterial, MeshMaterials, Texture, embedded_texture_id, encode,
};

use crate::{
    gltf_image, gltf_shared_texture::SharedTextures, gltf_source::SourceDocument, image_source,
    mesh_import::MeshTextures, rgba_ktx,
};

const SRGB_ROLES: [bool; 5] = [true, false, false, false, true];
const MAX_MATERIALS: usize = 128;

#[derive(Clone, Copy)]
pub struct PrimitiveMaterial {
    pub factors: MeshMaterial,
    pub vertex_color: Vec4,
    pub tex_coords: [Option<u32>; 5],
    pub slot: Option<u16>,
}

struct PendingMaterial {
    definition: ImportedMaterial,
    images: [Option<usize>; 5],
}

#[derive(Default)]
pub struct MaterialCooker {
    primitives: HashMap<Option<usize>, PrimitiveMaterial>,
    materials: Vec<PendingMaterial>,
    images: BTreeMap<usize, [bool; 2]>,
}

impl MaterialCooker {
    pub fn select(
        &mut self,
        material: gltf::Material<'_>,
        root: &gltf::json::Root,
    ) -> Result<PrimitiveMaterial> {
        let index = material.index();
        if let Some(selected) = self.primitives.get(&index) {
            return Ok(*selected);
        }
        let (factors, base_color) = read_factors(&material)?;
        let emissive = read_emissive(&material)?;
        let pbr = material.pbr_metallic_roughness();
        let normal = material.normal_texture();
        let occlusion = material.occlusion_texture();
        let mut tex_coords = [None; 5];
        let mut images = [None; 5];
        let mut samplers = [None; 5];
        let bindings = [
            pbr.base_color_texture().map(texture_binding),
            pbr.metallic_roughness_texture().map(texture_binding),
            normal
                .as_ref()
                .map(|info| (info.tex_coord(), info.texture())),
            occlusion
                .as_ref()
                .map(|info| (info.tex_coord(), info.texture())),
            material.emissive_texture().map(texture_binding),
        ];
        for (index, binding) in bindings.into_iter().enumerate() {
            if let Some((set, texture)) = binding {
                tex_coords[index] = Some(set);
                let image = root.textures[texture.index()].source.value();
                ensure!(
                    image < root.images.len(),
                    "glTF texture {} requires a core PNG or JPEG image source",
                    texture.index()
                );
                images[index] = Some(image);
                samplers[index] = Some(import_sampler(texture.sampler()));
                self.images.entry(image).or_default()[usize::from(SRGB_ROLES[index])] = true;
            }
        }
        let alpha_mode = match material.alpha_mode() {
            AlphaMode::Opaque => ImportedAlphaMode::Opaque,
            AlphaMode::Mask => ImportedAlphaMode::Mask,
            AlphaMode::Blend => ImportedAlphaMode::Blend,
        };
        let mut selected = PrimitiveMaterial {
            factors,
            vertex_color: base_color,
            tex_coords,
            slot: None,
        };
        if tex_coords.iter().any(Option::is_some)
            || alpha_mode != ImportedAlphaMode::Opaque
            || emissive != [0.0; 3]
        {
            ensure!(
                self.materials.len() < MAX_MATERIALS,
                "too many imported glTF materials (maximum {MAX_MATERIALS})"
            );
            selected.slot = Some(self.materials.len() as u16);
            selected.vertex_color = Vec4::ONE;
            self.materials.push(PendingMaterial {
                definition: ImportedMaterial {
                    name: material.name().map(str::to_owned),
                    base_color: base_color.to_array(),
                    metallic: factors.metallic,
                    roughness: factors.roughness,
                    base_color_texture: None,
                    metallic_roughness_texture: None,
                    normal_texture: None,
                    normal_scale: normal.map_or(1.0, |info| info.scale()),
                    occlusion_texture: None,
                    occlusion_strength: occlusion.map_or(1.0, |info| info.strength()),
                    emissive,
                    emissive_texture: None,
                    alpha_mode,
                    alpha_cutoff: material.alpha_cutoff().unwrap_or(0.5),
                    samplers,
                },
                images,
            });
        }
        self.primitives.insert(index, selected);
        Ok(selected)
    }

    pub fn finish(
        self,
        primitive_materials: Vec<Option<u16>>,
        source: &mut SourceDocument,
        texture_budget: usize,
    ) -> Result<Option<MeshMaterials>> {
        self.finish_with_shared_textures(
            primitive_materials,
            source,
            texture_budget,
            None,
            &MeshTextures::default(),
        )
    }

    pub fn finish_with_shared_textures(
        self,
        primitive_materials: Vec<Option<u16>>,
        source: &mut SourceDocument,
        texture_budget: usize,
        shared: Option<&SharedTextures>,
        policy: &MeshTextures,
    ) -> Result<Option<MeshMaterials>> {
        if self.materials.is_empty() {
            return Ok(None);
        }
        let mut remaining_texture_bytes = texture_budget;
        let mut remaining_source_bytes = MAX_FILE_BYTES;
        let mut textures = BTreeMap::new();
        let mut dependencies = BTreeMap::new();
        let mut texture_ids: HashMap<(usize, bool), AssetId> = HashMap::new();
        for (index, mut transfers) in self.images {
            let image_budget = shared.map_or(texture_budget, |_| MAX_FILE_BYTES);
            let context = || format!("import glTF image {index}");
            let image = gltf_image::read(source, index, &mut remaining_source_bytes)
                .with_context(context)?;
            // The temporary RGBA mip chain may exceed the final compressed asset budget.
            let decoder = image.decoder(96 * 1024 * 1024).with_context(context)?;
            let alpha = self.materials.iter().any(|material| {
                material.images[0] == Some(index)
                    && material.definition.alpha_mode != ImportedAlphaMode::Opaque
            });
            let encodings =
                [false, true].map(|srgb| policy.select(decoder.dimensions(), srgb, alpha));
            if transfers.iter().zip(&encodings).any(|(&needed, encoding)| {
                needed && encoding.codec == crate::mesh_texture::Codec::Rgba8
            }) {
                let (width, height) = decoder.dimensions();
                rgba_ktx::check_size(width, height, image_budget).with_context(context)?;
            }
            let memos = encodings
                .each_ref()
                .map(|encoding| shared.and_then(|shared| shared.memo(&image, encoding.codec)));
            for (srgb, needed) in [false, true].into_iter().zip(&mut transfers) {
                if *needed
                    && let Some(memo) = &memos[usize::from(srgb)]
                    && let Some(dependency) = memo
                        .lookup(srgb, decoder.dimensions())
                        .with_context(context)?
                {
                    texture_ids.insert((index, srgb), dependency.id.clone());
                    dependencies.insert(dependency.id.clone(), dependency);
                    *needed = false;
                }
            }
            if !transfers.into_iter().any(|needed| needed) {
                continue;
            }
            let pixels = image_source::decode_pixels(decoder, "glTF").with_context(context)?;
            for (srgb, needed) in [false, true].into_iter().zip(transfers) {
                if !needed {
                    continue;
                }
                let ktx = encodings[usize::from(srgb)]
                    .encode(rgba_ktx::encode(&pixels, srgb), srgb, pixels.dimensions())
                    .with_context(context)?;
                let id = embedded_texture_id(&ktx);
                if let Some(shared) = shared {
                    let dependency = match dependencies.entry(id.clone()) {
                        Entry::Occupied(entry) => entry.into_mut(),
                        Entry::Vacant(entry) => {
                            let asset = encode(
                                &id,
                                AssetKind::Texture,
                                Texture::SCHEMA_VERSION,
                                &[],
                                &ktx,
                            )?;
                            let dependency = Dependency {
                                kind: DependencyKind::Asset,
                                id: id.clone(),
                                hash: Asset::decode(&asset)?.hash,
                            };
                            shared
                                .directory
                                .install_shared_texture(&dependency, &asset)?;
                            entry.insert(dependency)
                        }
                    };
                    if let Some(memo) = &memos[usize::from(srgb)] {
                        memo.record(srgb, dependency)?;
                    }
                } else if let Entry::Vacant(entry) = textures.entry(id.clone()) {
                    remaining_texture_bytes = remaining_texture_bytes
                        .checked_sub(ktx.len())
                        .context("embedded glTF textures exceed the cooked asset size limit")?;
                    entry.insert(Texture::from_ktx2(ktx).context("validate cooked glTF texture")?);
                }
                texture_ids.insert((index, srgb), id);
            }
        }
        source.dependencies.extend(dependencies.into_values());
        let materials = self
            .materials
            .into_iter()
            .map(|pending| {
                let mut definition = pending.definition;
                let targets = [
                    &mut definition.base_color_texture,
                    &mut definition.metallic_roughness_texture,
                    &mut definition.normal_texture,
                    &mut definition.occlusion_texture,
                    &mut definition.emissive_texture,
                ];
                for ((target, index), srgb) in
                    targets.into_iter().zip(pending.images).zip(SRGB_ROLES)
                {
                    *target = index.map(|index| texture_ids[&(index, srgb)].clone());
                }
                definition
            })
            .collect();
        Ok(Some(MeshMaterials {
            primitive_materials,
            materials,
            textures,
        }))
    }
}

fn texture_binding(info: Info<'_>) -> (u32, gltf::Texture<'_>) {
    (info.tex_coord(), info.texture())
}

fn import_sampler(sampler: Sampler<'_>) -> ImportedSampler {
    fn wrap(mode: WrappingMode) -> ImportedWrap {
        match mode {
            WrappingMode::ClampToEdge => ImportedWrap::ClampToEdge,
            WrappingMode::Repeat => ImportedWrap::Repeat,
            WrappingMode::MirroredRepeat => ImportedWrap::MirrorRepeat,
        }
    }
    ImportedSampler {
        wrap_u: wrap(sampler.wrap_s()),
        wrap_v: wrap(sampler.wrap_t()),
        mag_filter: match sampler.mag_filter().unwrap_or(MagFilter::Linear) {
            MagFilter::Nearest => ImportedMagFilter::Nearest,
            MagFilter::Linear => ImportedMagFilter::Linear,
        },
        min_filter: match sampler
            .min_filter()
            .unwrap_or(MinFilter::LinearMipmapLinear)
        {
            MinFilter::Nearest => ImportedMinFilter::Nearest,
            MinFilter::Linear => ImportedMinFilter::Linear,
            MinFilter::NearestMipmapNearest => ImportedMinFilter::NearestMipmapNearest,
            MinFilter::LinearMipmapNearest => ImportedMinFilter::LinearMipmapNearest,
            MinFilter::NearestMipmapLinear => ImportedMinFilter::NearestMipmapLinear,
            MinFilter::LinearMipmapLinear => ImportedMinFilter::LinearMipmapLinear,
        },
    }
}

fn read_factors(material: &gltf::Material<'_>) -> Result<(MeshMaterial, Vec4)> {
    let pbr = material.pbr_metallic_roughness();
    let mesh_material = MeshMaterial {
        metallic: pbr.metallic_factor(),
        roughness: pbr.roughness_factor(),
    };
    mesh_material.validate()?;
    let base_color = pbr.base_color_factor();
    ensure!(
        base_color.iter().all(|value| (0.0..=1.0).contains(value)),
        "glTF base color factor outside 0..=1"
    );
    Ok((mesh_material, Vec4::from_array(base_color)))
}

fn read_emissive(material: &gltf::Material<'_>) -> Result<[f32; 3]> {
    let factor = material.emissive_factor();
    ensure!(
        factor.iter().all(|value| (0.0..=1.0).contains(value)),
        "glTF emissiveFactor outside 0..=1"
    );
    let strength = material.emissive_strength().unwrap_or(1.0);
    ensure!(
        strength.is_finite() && strength >= 0.0,
        "glTF KHR_materials_emissive_strength.emissiveStrength must be finite and nonnegative"
    );
    Ok(factor.map(|value| value * strength))
}
