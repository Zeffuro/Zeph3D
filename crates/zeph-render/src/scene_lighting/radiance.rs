use std::{collections::HashMap, sync::Arc};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_rhi::{
    AlphaMode, LightingVertex, TextureSampler,
    radiance_3d::{
        self, MAX_TRANSPORT_TEXELS, MAX_TRANSPORT_TEXTURE_DIMENSION, MAX_TRANSPORT_TEXTURES,
        MAX_TRANSPORT_TRIANGLES, MaterialTriangle, Plan, TextureSample, TransportTexture,
    },
    radiance_geometry::{RadianceTriangle, RadianceVertex},
};

use super::LightingMesh;
use crate::{Project, material_library::SurfaceMaterial, presenter::SurfaceKind};

mod cache;
pub(super) use cache::Cache;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct RadianceCascades {
    pub rays_per_receiver: u32,
}

impl Default for RadianceCascades {
    fn default() -> Self {
        Self {
            rays_per_receiver: radiance_3d::MAX_RAYS_PER_RECEIVER,
        }
    }
}

impl RadianceCascades {
    pub(super) fn prepare(
        self,
        project: &Project,
        vertices: &[LightingVertex],
        materials: &LightingMesh,
    ) -> Result<Option<Arc<Plan>>> {
        if materials.vertices.is_empty() {
            return Ok(Plan::from_flat_vertices(vertices, self.rays_per_receiver)?.map(Arc::new));
        }
        let ranges = materials.ranges.iter().filter_map(|range| {
            let SurfaceKind::Material(index) = range.kind else {
                return None;
            };
            let surface = &materials.materials[index];
            (surface.definition.alpha_mode != AlphaMode::Blend).then_some((range, surface))
        });
        let count: usize = ranges
            .clone()
            .map(|(range, _)| (range.end - range.start) as usize / 3)
            .sum();
        ensure!(
            vertices.len() / 3 + count <= MAX_TRANSPORT_TRIANGLES,
            "3D radiance exceeds its {MAX_TRANSPORT_TRIANGLES}-triangle budget"
        );
        let mut textures = TransportImages::default();
        let mut triangles = Vec::with_capacity(count);
        let mut triangle_starts = Vec::with_capacity(count);
        for (range, surface) in ranges {
            let definition = &surface.definition;
            let (mask, emissive) = textures.material(project, surface)?;
            let start = range.start;
            let range = start as usize..range.end as usize;
            let (corners, trailing) = materials.vertices[range.clone()].as_chunks::<3>();
            ensure!(
                trailing.is_empty(),
                "invalid HDR radiance material triangle range"
            );
            let details = materials.details[range.clone()].as_chunks::<3>().0;
            let uvs = materials.uvs[range].as_chunks::<3>().0;
            for (index, ((corners, details), uvs)) in
                corners.iter().zip(details).zip(uvs).enumerate()
            {
                let [red, green, blue, _] = details[0].emissive_occlusion;
                triangle_starts.push(start + 3 * index as u32);
                triangles.push(MaterialTriangle {
                    triangle: RadianceTriangle {
                        vertices: corners.map(|vertex| {
                            let [x, y, z, _] = vertex.clip_position;
                            let [nx, ny, nz, _] = vertex.normal_roughness;
                            RadianceVertex {
                                position: [x, y, z],
                                normal: [nx, ny, nz],
                                color: vertex.color,
                                emissive: [red, green, blue],
                                uv: vertex.uv,
                            }
                        }),
                        material: None,
                        alpha: definition.alpha_mode,
                        double_sided: corners[0].view_metallic[0] != 1.0,
                    },
                    emissive_uvs: uvs.map(|uv| uv.emissive),
                    alpha_cutoff: details[0].alpha_cutoff,
                    mask,
                    emissive,
                });
            }
        }
        let images = textures.images();
        Ok(Plan::from_streamed_material_triangles(
            vertices,
            &triangles,
            &images,
            u32::try_from(materials.vertices.len())?,
            &triangle_starts,
            self.rays_per_receiver,
        )?
        .map(Arc::new))
    }
}

#[derive(Default)]
struct TransportImages {
    indices: HashMap<AssetId, usize>,
    decoded: Vec<TransportImage>,
    texels: usize,
}

struct TransportImage {
    width: u32,
    height: u32,
    srgb: bool,
    rgba8: Vec<u8>,
}

impl TransportImages {
    fn images(&self) -> Vec<TransportTexture<'_>> {
        self.decoded
            .iter()
            .map(|image| TransportTexture {
                width: image.width,
                height: image.height,
                srgb: image.srgb,
                rgba8: &image.rgba8,
            })
            .collect()
    }

    fn material(
        &mut self,
        project: &Project,
        surface: &SurfaceMaterial,
    ) -> Result<(Option<TextureSample>, Option<TextureSample>)> {
        let definition = &surface.definition;
        let [mask_sampler, emission_sampler] = surface.radiance_samplers();
        let mask = if definition.alpha_mode.is_masked() {
            self.sample(
                project,
                definition.base_color_texture.as_ref(),
                mask_sampler,
            )?
        } else {
            None
        };
        let emissive =
            if definition.emissive != [0.0; 3] && definition.alpha_mode != AlphaMode::Blend {
                self.sample(
                    project,
                    definition.emissive_texture.as_ref(),
                    emission_sampler,
                )?
            } else {
                None
            };
        Ok((mask, emissive))
    }

    fn sample(
        &mut self,
        project: &Project,
        id: Option<&AssetId>,
        sampler: TextureSampler,
    ) -> Result<Option<TextureSample>> {
        let Some(id) = id else { return Ok(None) };
        if let Some(&texture) = self.indices.get(id) {
            return Ok(Some(TextureSample { texture, sampler }));
        }
        let source = project
            .textures
            .get(id)
            .with_context(|| format!("missing radiance transport texture {id}"))?;
        let [width, height] = source.dimensions();
        let texels = width as usize * height as usize;
        ensure!(
            width <= MAX_TRANSPORT_TEXTURE_DIMENSION
                && height <= MAX_TRANSPORT_TEXTURE_DIMENSION
                && self.indices.len() < MAX_TRANSPORT_TEXTURES
                && texels <= MAX_TRANSPORT_TEXELS - self.texels,
            "radiance transport texture {id} exceeds the texture budget"
        );
        let pixels = source
            .transcode(false)
            .with_context(|| format!("decode radiance transport texture {id}"))?;
        let rgba8 = pixels
            .mips
            .into_iter()
            .next()
            .context("missing radiance base mip")?;
        let texture = self.decoded.len();
        self.indices.insert(id.clone(), texture);
        self.texels += texels;
        self.decoded.push(TransportImage {
            width,
            height,
            srgb: pixels.srgb,
            rgba8,
        });
        Ok(Some(TextureSample { texture, sampler }))
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use zeph_rhi::{Extent, TextureSlots};

    use crate::{Project, SceneRenderer, SceneTextureCache};

    use super::*;

    #[test]
    fn authored_radiance_plan_is_shared_across_camera_frames() -> Result<()> {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase/project.json");
        let project = Project::load(&path)?;
        for (scene, textured) in [
            ("radiance-cascades-3d", false),
            ("radiance-cascades-materials", true),
        ] {
            let index = project.scene_index(Some(scene))?;
            let mut renderer = SceneRenderer::new(&project, index)?;
            let mut cache = SceneTextureCache::default();
            let mut slots = TextureSlots::default();
            renderer.prepare_textures(&project, &mut cache, |_| Ok(slots.insert(())))?;
            let mut capture = |width, height, time| {
                renderer
                    .frame(&project, Extent { width, height }, time)?
                    .with_textures(&cache, None, |frame| {
                        frame.validate()?;
                        assert_eq!(!frame.material_details.is_empty(), textured);
                        assert!(frame.uses_3d_radiance());
                        let plan = frame.lighting.unwrap().radiance_3d.unwrap();
                        let words = plan.scene_words();
                        assert_eq!(words[words[22] as usize + 6] != 0, textured);
                        assert_eq!(
                            plan.flat_vertex_count() as usize,
                            frame.lighting.unwrap().vertices.len()
                        );
                        assert_eq!(plan.material_vertex_count() as usize, frame.vertices.len());
                        if !textured {
                            let rebuilt = Plan::from_frame(frame, 256)?.unwrap();
                            assert_eq!(words, rebuilt.scene_words());
                            assert_eq!(plan.packet_uploads(), rebuilt.packet_uploads());
                            assert_eq!(plan.receiver_map(), rebuilt.receiver_map());
                        }
                        Ok(Arc::clone(plan))
                    })
            };
            let first = capture(640, 400, Duration::ZERO)?;
            let resized = capture(520, 420, Duration::from_secs(3))?;
            assert!(Arc::ptr_eq(&first, &resized));
        }
        Ok(())
    }

    #[test]
    fn authored_rays_have_a_bounded_default() -> Result<()> {
        let defaults: RadianceCascades = serde_json::from_str("{}")?;
        assert_eq!(defaults.rays_per_receiver, 256);
        assert!(serde_json::from_str::<RadianceCascades>(r#"{ "unrecognized": 3 }"#).is_err());
        Ok(())
    }

    #[test]
    fn indexed_radiance_reuses_the_plan_across_orbit_and_resize() -> Result<()> {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase/project.json");
        let project = Project::load(&path)?;
        let mut renderer = SceneRenderer::new(
            &project,
            project.scene_index(Some("radiance-cascades-indexed"))?,
        )?;
        let mut cache = SceneTextureCache::default();
        let mut slots = TextureSlots::default();
        renderer.prepare_textures(&project, &mut cache, |_| Ok(slots.insert(())))?;
        let mut capture = |width, height, elapsed| {
            renderer
                .frame(&project, Extent { width, height }, elapsed)?
                .with_textures(&cache, None, |frame| {
                    frame.validate()?;
                    assert!(frame.uses_3d_radiance());
                    assert!(frame.visibility.unwrap().mesh().unwrap().lod_level_count() > 1);
                    let plan = frame.lighting.unwrap().radiance_3d.unwrap();
                    assert!(!plan.indexed_lookup_words().is_empty());
                    Ok(Arc::clone(plan))
                })
        };
        let first = capture(640, 400, Duration::ZERO)?;
        let second = capture(520, 380, Duration::from_secs(2))?;
        assert!(Arc::ptr_eq(&first, &second));
        Ok(())
    }
}
