use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use glam::{Mat4, Vec3, Vec4};
use zeph_asset::AssetId;
use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, Frame, FrameStatus, LightingFrame, MaterialDetailVertex,
    MaterialUvVertex, Renderer, TerrainPaint, TextureHandle, UI_TEXT_EFFECT, Vertex,
    VisibilityFrame, VisibilityInstance,
};

use crate::{
    AuthoredMaterial, Project, Scene, SceneTextureCache, TextureSource, ViewStyle,
    geometry::QUAD_VERTICES,
    material_library::SurfaceMaterial,
    materials::View,
    runtime_ui::{images, is_shaped_glyph},
    scene_lighting::PreparedLighting,
    terrain::{TerrainMesh, TerrainSurface},
};

#[cfg(test)]
mod coverage_tests;
mod indexed;
#[cfg(test)]
mod indexed_entities_tests;
#[cfg(test)]
mod outline_tests;
#[cfg(test)]
mod sampling_tests;
#[cfg(test)]
mod sprite_tests;
mod texture_demand;
pub use texture_demand::IndexedTextureDemand;

impl super::SceneRenderer {
    pub fn prepare_textures(
        &self,
        project: &Project,
        cache: &mut SceneTextureCache,
        mut upload: impl FnMut(TextureSource<'_>) -> Result<TextureHandle>,
    ) -> Result<()> {
        let (assets, white) = self.texture_requests(project);
        cache.prepare(project, assets, white, &mut upload)?;
        self.prepare_material_decals(cache, |sources| {
            sources.iter().copied().map(&mut upload).collect()
        })
    }

    pub fn prepare_textures_batched(
        &self,
        project: &Project,
        cache: &mut SceneTextureCache,
        mut upload: impl FnMut(&[TextureSource<'_>]) -> Result<Vec<TextureHandle>>,
    ) -> Result<()> {
        let (assets, white) = self.texture_requests(project);
        cache.prepare_batched(project, assets, white, &mut upload)?;
        self.prepare_material_decals(cache, upload)
    }

    pub fn prepare_material_decals(
        &self,
        cache: &mut SceneTextureCache,
        mut upload: impl FnMut(&[TextureSource<'_>]) -> Result<Vec<TextureHandle>>,
    ) -> Result<()> {
        let Some(scene) = self.material_decals.as_deref() else {
            cache.set_material_atlases(&[], None);
            return Ok(());
        };
        let atlas = &scene.atlas;
        if cache.material_atlases(&atlas.sources).is_none() {
            let pixels = atlas.assemble()?;
            let sources = pixels.uploads().map(TextureSource::Generated);
            let handles = upload(&sources)?
                .try_into()
                .ok()
                .context("material decal upload must return two atlas handles")?;
            cache.set_material_atlases(&atlas.sources, Some(handles));
        }
        Ok(())
    }

    fn texture_requests<'a>(
        &'a self,
        project: &'a Project,
    ) -> (impl Iterator<Item = &'a AssetId>, bool) {
        let scene = &project.scenes[self.scene];
        let hdr = self.lighting.as_ref();
        let indexed = self
            .authored_indexed
            .as_ref()
            .map(|batch| {
                let (_, materials, ranges) = batch.draw_data();
                (materials, ranges)
            })
            .or_else(|| {
                self.mesh_visibility
                    .as_ref()
                    .and_then(|mesh| mesh.surface_data())
            });
        let complete_materials = hdr.is_some() || indexed.is_some();
        let surfaces = hdr.map_or(self.surfaces.materials.as_slice(), |lighting| {
            lighting.material_mesh.materials.as_slice()
        });
        let surfaces = indexed.map_or(surfaces, |(materials, _)| materials);
        let materials = surfaces
            .iter()
            .map(|surface| &surface.definition)
            .filter(move |_| complete_materials || scene.style == ViewStyle::Standard);
        let terrain = self.terrain.as_ref().and_then(TerrainMesh::surface);
        let needs_white = scene.hdr().is_some()
            || self.movement_trails
            || terrain.is_some()
            || self
                .authored_indexed
                .as_ref()
                .is_some_and(|batch| batch.has_skinned_prefabs())
            || materials.clone().any(|material| {
                if complete_materials {
                    material.needs_complete_white()
                } else {
                    material.needs_white()
                }
            });
        let assets = scene
            .texture_id()
            .into_iter()
            .chain(self.runtime_ui.iter().flat_map(|ui| ui.image_textures()))
            .chain(scene.environment_asset())
            .chain(terrain.into_iter().flat_map(TerrainSurface::texture_ids))
            .chain(self.decals.iter().flat_map(|decals| decals.textures()))
            .chain(self.surfaces.sprite_texture_ids())
            .chain(self.entity_skins.prefab_texture_ids())
            .chain(materials.flat_map(AuthoredMaterial::texture_ids));
        (assets, needs_white)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SurfaceRange {
    pub start: u32,
    pub end: u32,
    pub kind: SurfaceKind,
    pub separate_uvs: bool,
    pub indexed_solid: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SurfaceKind {
    Material(usize),
    Decal(usize),
    Particle,
    Trail,
    Sprite(AlphaMode),
    EntitySprite(usize),
    MeshOutline,
}

impl SurfaceKind {
    pub(crate) fn material(self) -> usize {
        let Self::Material(index) = self else {
            unreachable!("mesh surface requires a material index");
        };
        index
    }
}

pub struct SceneFrame<'a> {
    pub clear: [f32; 4],
    pub(super) alpha_to_coverage: bool,
    pub(super) material_anisotropy: u16,
    pub vertices: &'a [Vertex],
    pub(super) material_details: &'a [MaterialDetailVertex],
    pub(super) material_uvs: &'a [MaterialUvVertex],
    pub(super) textured_start: u32,
    pub(super) screen_overlay_start: Option<u32>,
    pub(super) font_blend: bool,
    pub(super) font_effects: bool,
    pub(super) screen_images: Option<images::Draws<'a>>,
    pub(super) guide_end: Option<u32>,
    pub(super) materials: &'a [SurfaceMaterial],
    pub(super) decal_textures: &'a [AssetId],
    pub(super) material_decals: Option<&'a super::decals::MaterialDecalScene>,
    pub(super) entity_sprites: &'a [Option<super::mesh::EntitySprite>],
    pub(super) surface_ranges: &'a [SurfaceRange],
    pub(super) project_shaders: &'a [super::project_shader::Span],
    pub(super) blend_order: &'a [(usize, f32)],
    pub(super) movement_trail_draws: bool,
    pub(super) draws: &'a mut Vec<Draw>,
    pub(super) indexed_stream_draws: Option<&'a mut Vec<Draw>>,
    pub(super) indexed_sprite_ranges: &'a [SurfaceRange],
    pub(super) lighting: Option<LightingFrame<'a>>,
    pub(super) terrain: Option<&'a TerrainSurface>,
    pub(super) radiance_2d: Option<zeph_rhi::radiance_2d::Lighting<'a>>,
    pub(super) environment_asset: Option<&'a AssetId>,
    pub(super) visibility: Option<VisibilityFrame<'a>>,
}

impl<'a> SceneFrame<'a> {
    fn new(scene: &Scene, elapsed: Duration, draws: &'a mut Vec<Draw>) -> Self {
        Self {
            clear: scene.clear(elapsed.as_secs_f32()),
            alpha_to_coverage: scene.alpha_to_coverage(),
            material_anisotropy: scene.material_anisotropy(),
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            textured_start: 0,
            screen_overlay_start: None,
            font_blend: false,
            font_effects: false,
            screen_images: None,
            guide_end: None,
            materials: &[],
            decal_textures: &[],
            material_decals: None,
            entity_sprites: &[],
            surface_ranges: &[],
            project_shaders: &[],
            blend_order: &[],
            movement_trail_draws: false,
            draws,
            indexed_stream_draws: None,
            indexed_sprite_ranges: &[],
            lighting: None,
            terrain: None,
            radiance_2d: None,
            environment_asset: None,
            visibility: None,
        }
    }

    pub(super) fn from_lighting(
        scene: &Scene,
        lighting: &'a PreparedLighting,
        camera: View,
        elapsed: Duration,
        draws: &'a mut Vec<Draw>,
    ) -> Self {
        let mesh = &lighting.material_mesh;
        Self {
            vertices: &mesh.vertices,
            material_details: &mesh.details,
            material_uvs: &mesh.uvs,
            textured_start: mesh.vertices.len() as u32,
            materials: &mesh.materials,
            surface_ranges: &mesh.ranges,
            blend_order: &mesh.blend_order,
            lighting: Some(lighting.frame(camera, elapsed.as_secs_f32())),
            environment_asset: lighting.environment_asset(),
            ..Self::new(scene, elapsed, draws)
        }
    }

    pub fn vertex_count(&self) -> usize {
        self.vertices.len() + self.lighting.map_or(0, |lighting| lighting.vertices.len())
    }

    pub fn visibility_instances(&self) -> Option<&[VisibilityInstance]> {
        self.visibility.map(|batch| batch.instances())
    }

    pub fn projected_positions(&self) -> impl Iterator<Item = [f32; 4]> + '_ {
        let lighting = self.lighting.map(|lighting| {
            (
                Mat4::from_cols_array_2d(&lighting.uniforms.camera_matrix),
                lighting.vertices,
            )
        });
        let camera = lighting.map(|(clip, _)| clip);
        let material_vertices = self.material_details.len();
        lighting
            .into_iter()
            .flat_map(|(clip, vertices)| {
                vertices.iter().map(move |vertex| {
                    (clip * Vec3::from_array(vertex.position).extend(1.0)).to_array()
                })
            })
            .chain(
                self.vertices
                    .iter()
                    .enumerate()
                    .map(move |(index, vertex)| {
                        camera
                            .filter(|_| index < material_vertices)
                            .map_or(vertex.clip_position, |clip| {
                                (clip * Vec4::from_array(vertex.clip_position)).to_array()
                            })
                    }),
            )
    }

    pub fn particle_count(&self) -> usize {
        self.surface_ranges
            .iter()
            .filter(|range| range.kind == SurfaceKind::Particle)
            .count()
    }

    pub fn submit(
        self,
        renderer: &mut dyn Renderer,
        texture: Option<TextureHandle>,
    ) -> Result<FrameStatus> {
        self.with_frame(texture, |frame| renderer.draw(frame))
    }

    pub fn with_frame<T>(
        self,
        texture: Option<TextureHandle>,
        use_frame: impl FnOnce(Frame<'_>) -> Result<T>,
    ) -> Result<T> {
        ensure!(
            self.environment_asset.is_none(),
            "scene environment map was not uploaded"
        );
        ensure!(
            self.entity_sprites.is_empty(),
            "entity sprite textures require the scene texture cache"
        );
        ensure!(
            self.terrain.is_none_or(|terrain| !terrain.is_painted()),
            "terrain paint requires the scene texture cache"
        );
        ensure!(
            self.material_decals.is_none(),
            "material decals require the scene texture cache"
        );
        self.with_draws(
            texture,
            None,
            None,
            |_, _| bail!("scene material textures were not uploaded"),
            |_| bail!("scene runtime UI image textures were not uploaded"),
            use_frame,
        )
    }

    pub fn with_textures<T>(
        mut self,
        cache: &SceneTextureCache,
        sprite: Option<&AssetId>,
        use_frame: impl FnOnce(Frame<'_>) -> Result<T>,
    ) -> Result<T> {
        let sprite = sprite.map(|asset| cache.resolve(Some(asset))).transpose()?;
        if let Some(scene) = self.material_decals.filter(|scene| scene.has_projectors()) {
            let atlases = cache
                .material_atlases(&scene.atlas.sources)
                .context("projected material atlases were not uploaded")?;
            self.lighting
                .as_mut()
                .context("projected materials require HDR lighting")?
                .material_decals = Some(scene.frame(atlases));
        }
        if let (Some(lighting), Some(asset)) = (&mut self.lighting, self.environment_asset) {
            lighting.environment = Some(cache.resolve(Some(asset))?);
            if lighting.shows_sky() && lighting.uniforms.eye[3] == 0.0 {
                let clip = Mat4::from_cols_array_2d(&lighting.uniforms.camera_matrix);
                lighting.uniforms.sky_matrix = clip.inverse().to_cols_array_2d();
            }
        }
        let complete_materials = self.lighting.is_some() || self.visibility.is_some();
        let anisotropy = self.material_anisotropy;
        let white = if self.movement_trail_draws {
            Some(cache.resolve(None)?)
        } else {
            self.lighting.and_then(|_| cache.resolve(None).ok())
        };
        let terrain = self
            .terrain
            .filter(|terrain| terrain.is_painted())
            .map(|terrain| terrain.binding(cache))
            .transpose()?;
        self.with_draws(
            sprite,
            white,
            terrain,
            |surface, separate_uvs| {
                cache.material(surface, separate_uvs, complete_materials, anisotropy)
            },
            |id| cache.resolve(Some(id)),
            use_frame,
        )
    }

    fn with_draws<T>(
        mut self,
        sprite: Option<TextureHandle>,
        white: Option<TextureHandle>,
        terrain: Option<TerrainPaint<'a>>,
        material: impl Fn(&SurfaceMaterial, bool) -> Result<DrawTexture>,
        image: impl Fn(&AssetId) -> Result<TextureHandle>,
        use_frame: impl FnOnce(Frame<'_>) -> Result<T>,
    ) -> Result<T> {
        let alpha = |mode| {
            if self.alpha_to_coverage && mode == AlphaMode::Mask {
                AlphaMode::Coverage
            } else {
                mode
            }
        };
        if let Some(visibility) = self.visibility {
            self.draws.clear();
            let fixed_ranges = visibility.mesh().is_some_and(|mesh| {
                !mesh.draw_group_ends().is_empty() || mesh.lod_level_count() > 1
            });
            // Keep a single opaque pipeline for texture-heavy batches.
            let use_solid = self.lighting.is_some()
                && self.surface_ranges.iter().all(|range| {
                    range.indexed_solid
                        || self.materials[range.kind.material()].definition.alpha_mode
                            != AlphaMode::Opaque
                });
            for range in self.surface_ranges {
                let surface = &self.materials[range.kind.material()];
                let mapped = material(surface, true)?;
                let texture = Some(match mapped {
                    DrawTexture::DetailedMaterial { base_color, .. }
                        if use_solid && range.indexed_solid =>
                    {
                        DrawTexture::SolidMaterial { white: base_color }
                    }
                    _ => mapped,
                });
                let alpha = alpha(surface.definition.alpha_mode);
                if fixed_ranges || alpha == AlphaMode::Blend {
                    self.draws.push(Draw {
                        first_vertex: range.start,
                        vertex_count: range.end - range.start,
                        texture,
                        alpha,
                    });
                } else {
                    append(self.draws, range.start, range.end, texture, alpha);
                }
            }
            let (visibility, vertices) = if let Some(draws) = self.indexed_stream_draws.take() {
                self.prepare_indexed_stream(draws, sprite, white, image)?;
                (visibility.with_stream_draws(draws), self.vertices)
            } else {
                (visibility, &[][..])
            };
            return use_frame(Frame {
                clear: self.clear,
                vertices,
                material_details: &[],
                material_uvs: &[],
                draws: self.draws,
                lighting: self.lighting,
                project_surfaces: &[],
                terrain,
                radiance_2d: None,
                visibility: Some(visibility),
            });
        }
        let total = self.vertices.len() as u32;
        let quad = QUAD_VERTICES as u32;
        let glyph_end = total
            - self
                .screen_images
                .map_or(0, |images| images.len() as u32 * quad);
        let hdr = self.lighting.is_some();
        let world_sprite = if hdr {
            DrawTexture::WorldSprite
        } else {
            DrawTexture::Sprite
        };
        ensure!(
            sprite.is_some()
                || (self.textured_start == glyph_end
                    && !self
                        .surface_ranges
                        .iter()
                        .any(|range| matches!(range.kind, SurfaceKind::Sprite(_)))),
            "scene texture was not uploaded"
        );
        self.draws.clear();
        let entity_sprites = self.entity_sprites;
        let entity_sprite = |index| entity_sprite_texture(entity_sprites, index, hdr, &image);
        let mut start = 0;
        for range in self.surface_ranges {
            append(self.draws, start, range.start, None, AlphaMode::Opaque);
            let binding = match range.kind {
                SurfaceKind::Material(index) => {
                    let surface = &self.materials[index];
                    let mode = surface.definition.alpha_mode;
                    if mode == AlphaMode::Blend {
                        None
                    } else {
                        Some((Some(material(surface, range.separate_uvs)?), alpha(mode)))
                    }
                }
                SurfaceKind::Sprite(AlphaMode::Opaque) => Some((
                    Some(world_sprite(sprite.expect("sprite was prepared"))),
                    AlphaMode::Opaque,
                )),
                SurfaceKind::EntitySprite(index) => {
                    Some((Some(entity_sprite(index)?), AlphaMode::Opaque))
                }
                SurfaceKind::MeshOutline => {
                    Some((mesh_outline_texture(hdr, white)?, AlphaMode::Opaque))
                }
                SurfaceKind::Particle
                | SurfaceKind::Trail
                | SurfaceKind::Sprite(_)
                | SurfaceKind::Decal(_) => None,
            };
            if let Some((texture, mode)) = binding {
                append(self.draws, range.start, range.end, texture, mode);
            }
            start = range.end;
        }
        let overlay_start = self.guide_end.unwrap_or(start);
        let ordered_ui = (self.font_blend || self.font_effects) && glyph_end > self.textured_start
            || self.screen_images.is_some_and(|images| images.blended);
        if hdr {
            append(
                self.draws,
                start,
                overlay_start,
                Some(DrawTexture::WorldGuide),
                AlphaMode::Opaque,
            );
        }
        if !hdr {
            let world_end = self.screen_overlay_start.unwrap_or(self.textured_start);
            let texture = self.radiance_2d.and(sprite).map(DrawTexture::Sprite);
            append(self.draws, start, world_end, texture, AlphaMode::Opaque);
            if self.screen_overlay_start.is_some() && !ordered_ui {
                append(
                    self.draws,
                    world_end,
                    self.textured_start,
                    Some(DrawTexture::ScreenOverlay(None)),
                    AlphaMode::Opaque,
                );
            }
        }
        let append_sprite = |draws: &mut Vec<Draw>| {
            let texture = if self.screen_overlay_start.is_some() {
                Some(DrawTexture::ScreenOverlay(sprite))
            } else {
                sprite.map(DrawTexture::Sprite)
            };
            append(
                draws,
                self.textured_start,
                glyph_end,
                texture,
                AlphaMode::Opaque,
            );
        };
        for &(index, _) in self.blend_order {
            let range = &self.surface_ranges[index];
            let texture = match range.kind {
                SurfaceKind::Material(index) => {
                    Some(material(&self.materials[index], range.separate_uvs)?)
                }
                SurfaceKind::Sprite(_) => sprite.map(world_sprite),
                SurfaceKind::EntitySprite(index) => Some(entity_sprite(index)?),
                SurfaceKind::Decal(index) => {
                    Some(world_sprite(image(&self.decal_textures[index])?))
                }
                SurfaceKind::Particle => None,
                SurfaceKind::Trail => Some(world_sprite(
                    white.context("the white texture for movement trails was not uploaded")?,
                )),
                SurfaceKind::MeshOutline => unreachable!("mesh outlines are opaque"),
            };
            append(
                self.draws,
                range.start,
                range.end,
                texture,
                AlphaMode::Blend,
            );
        }
        if hdr || ordered_ui {
            append_ordered_ui(
                self.draws,
                self.vertices,
                self.screen_overlay_start.unwrap_or(overlay_start),
                self.textured_start,
                (
                    sprite,
                    if self.font_blend {
                        AlphaMode::Blend
                    } else {
                        AlphaMode::Opaque
                    },
                ),
                self.screen_images,
                image,
            )?;
        } else {
            append_sprite(self.draws);
            if let Some(images) = self.screen_images {
                for index in 0..images.len() {
                    let start = glyph_end + index as u32 * quad;
                    let texture = DrawTexture::ScreenOverlay(Some(image(images.texture(index))?));
                    append(
                        self.draws,
                        start,
                        start + quad,
                        Some(texture),
                        AlphaMode::Opaque,
                    );
                }
            }
        }
        let frame = Frame {
            clear: self.clear,
            vertices: self.vertices,
            material_details: self.material_details,
            material_uvs: self.material_uvs,
            draws: self.draws,
            lighting: self.lighting,
            project_surfaces: &[],
            terrain,
            radiance_2d: self.radiance_2d,
            visibility: self.visibility,
        };
        if self.project_shaders.is_empty() || hdr {
            use_frame(frame)
        } else {
            let (draws, surfaces) =
                super::project_shader::split_draws(self.draws, self.project_shaders);
            use_frame(Frame {
                draws: &draws,
                project_surfaces: &surfaces,
                ..frame
            })
        }
    }
}

fn append_ordered_ui(
    draws: &mut Vec<Draw>,
    vertices: &[Vertex],
    mut solid: u32,
    glyph_start: u32,
    font: (Option<TextureHandle>, AlphaMode),
    images: Option<images::Draws<'_>>,
    resolve: impl Fn(&AssetId) -> Result<TextureHandle>,
) -> Result<()> {
    let end = vertices.len() as u32;
    let quad = QUAD_VERTICES as u32;
    let glyph_end = end - images.map_or(0, |images| images.len() as u32 * quad);
    debug_assert!(
        (glyph_start - solid).is_multiple_of(quad)
            && (glyph_end - glyph_start).is_multiple_of(quad)
    );
    let mut glyph = glyph_start;
    let mut image = glyph_end;
    let depth = |start, limit| {
        if start < limit {
            vertices[start as usize].clip_position[2]
        } else {
            f32::INFINITY
        }
    };
    while solid < glyph_start || glyph < glyph_end || image < end {
        let solid_depth = depth(solid, glyph_start);
        let glyph_depth = depth(glyph, glyph_end);
        let image_depth = depth(image, end);
        let (start, texture, alpha) = if solid_depth <= glyph_depth && solid_depth <= image_depth {
            let start = solid;
            solid += quad;
            (start, DrawTexture::ScreenOverlay(None), AlphaMode::Opaque)
        } else if glyph_depth <= image_depth {
            let start = glyph;
            glyph += quad;
            let vertex = &vertices[start as usize];
            let effect = vertex.view_metallic[3] == UI_TEXT_EFFECT;
            let atlas_v = if effect {
                vertex.normal_roughness[1]
            } else {
                vertex.uv[1]
            };
            let texture = if font.1 == AlphaMode::Blend && is_shaped_glyph(atlas_v) {
                DrawTexture::FilteredScreenOverlay(font.0.expect("shaped UI font was prepared"))
            } else {
                DrawTexture::ScreenOverlay(font.0)
            };
            (
                start,
                texture,
                if effect { AlphaMode::Blend } else { font.1 },
            )
        } else {
            let index = ((image - glyph_end) / quad) as usize;
            let images = images.expect("image range is present");
            let start = image;
            image += quad;
            let handle = resolve(images.texture(index))?;
            let texture = if images.is_typeface(index) {
                DrawTexture::FilteredScreenOverlay(handle)
            } else {
                DrawTexture::ScreenOverlay(Some(handle))
            };
            (start, texture, images.alpha(index))
        };
        append(draws, start, start + quad, Some(texture), alpha);
    }
    Ok(())
}

fn mesh_outline_texture(hdr: bool, white: Option<TextureHandle>) -> Result<Option<DrawTexture>> {
    if hdr {
        let white = white
            .ok_or_else(|| anyhow::anyhow!("mesh outline requires the scene texture cache"))?;
        Ok(Some(DrawTexture::WorldCutoutSprite(white)))
    } else {
        Ok(None)
    }
}

fn entity_sprite_texture(
    sprites: &[Option<super::mesh::EntitySprite>],
    index: usize,
    hdr: bool,
    image: impl Fn(&AssetId) -> Result<TextureHandle>,
) -> Result<DrawTexture> {
    let (texture, atlas) = sprites
        .get(index)
        .and_then(Option::as_ref)
        .context("missing entity sprite appearance")?
        .current_texture();
    let handle = image(texture)?;
    Ok(match (hdr, atlas) {
        (true, true) => DrawTexture::WorldAtlasSprite(handle),
        (true, false) => DrawTexture::WorldCutoutSprite(handle),
        (false, true) => DrawTexture::AtlasSprite(handle),
        (false, false) => DrawTexture::Sprite(handle),
    })
}

fn append(
    draws: &mut Vec<Draw>,
    start: u32,
    end: u32,
    texture: Option<DrawTexture>,
    alpha: AlphaMode,
) {
    debug_assert!(end >= start);
    if start == end {
        return;
    }
    let count = end - start;
    if let Some(draw) = draws.last_mut().filter(|draw| {
        draw.texture == texture
            && draw.alpha == alpha
            && draw.first_vertex + draw.vertex_count == start
    }) {
        draw.vertex_count += count;
    } else {
        draws.push(Draw {
            first_vertex: start,
            vertex_count: count,
            texture,
            alpha,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_ui_draws_preserve_the_boundary_with_world_geometry() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let project = Project::load(&root)?;
        let id = project.scene_index(Some("runtime-ui"))?;
        let mut renderer = crate::SceneRenderer::new(&project, id)?;
        let mut textures = SceneTextureCache::default();
        let mut slots = zeph_rhi::TextureSlots::default();
        renderer.prepare_textures(&project, &mut textures, |_| Ok(slots.insert(())))?;
        let extent = zeph_rhi::Extent {
            width: 960,
            height: 600,
        };
        renderer
            .frame(&project, extent, Duration::ZERO)?
            .with_textures(&textures, project.scenes[id].texture_id(), |frame| {
                frame.validate()?;
                assert!(frame.draws.iter().any(|draw| !draw.is_screen_overlay()));
                let mut overlay = frame.draws.iter().filter(|draw| draw.is_screen_overlay());
                assert!(
                    overlay
                        .next()
                        .is_some_and(|draw| draw.raster_texture().is_none())
                );
                assert!(
                    overlay
                        .any(|draw| matches!(draw.raster_texture(), Some(DrawTexture::Sprite(_))))
                );
                Ok(())
            })
    }

    #[test]
    fn scene_view_visibility_hides_screen_draws_only_in_authored_frames() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let project = Project::load(&root)?;
        let extent = zeph_rhi::Extent {
            width: 960,
            height: 600,
        };
        for scene in [
            "runtime-ui",
            "runtime-ui-images",
            "hdr-composition-workshop",
            "lane-battle-crowd",
        ] {
            let id = project.scene_index(Some(scene))?;
            let mut textures = SceneTextureCache::default();
            let mut slots = zeph_rhi::TextureSlots::default();
            let mut renderer = crate::SceneRenderer::authored(&project, id)?;
            renderer.prepare_textures(&project, &mut textures, |_| Ok(slots.insert(())))?;
            let counts = |renderer: &mut crate::SceneRenderer,
                          textures: &SceneTextureCache|
             -> Result<_> {
                renderer
                    .frame_at_current_pose(&project, extent, Duration::ZERO)?
                    .with_textures(textures, project.scenes[id].texture_id(), |frame| {
                        frame.validate()?;
                        let (world, screen): (Vec<&Draw>, Vec<&Draw>) = frame
                            .draws
                            .iter()
                            .partition(|draw| !draw.is_screen_overlay());
                        Ok((
                            world
                                .iter()
                                .map(|draw| (draw.first_vertex, draw.vertex_count, draw.texture))
                                .collect::<Vec<_>>(),
                            screen.len(),
                        ))
                    })
            };
            let shown = counts(&mut renderer, &textures)?;
            assert!(shown.1 > 0, "{scene}");
            assert!(renderer.set_authored_ui_hidden(true), "{scene}");
            assert_eq!(
                counts(&mut renderer, &textures)?,
                (shown.0.clone(), 0),
                "{scene}"
            );
            assert!(renderer.set_authored_ui_hidden(false), "{scene}");
            assert_eq!(counts(&mut renderer, &textures)?, shown, "{scene}");

            let mut live = crate::SceneRenderer::new(&project, id)?;
            live.prepare_textures(&project, &mut textures, |_| Ok(slots.insert(())))?;
            assert!(!live.set_authored_ui_hidden(true), "{scene}");
            assert!(counts(&mut live, &textures)?.1 > 0, "{scene}");
        }
        Ok(())
    }

    #[test]
    fn overlay_painter_order_interleaves_fill_and_glyph_batches() {
        let mut handles = zeph_rhi::TextureSlots::default();
        let font = handles.insert(());
        let mut vertices = Vec::new();
        for depth in [0.991, 0.994, 0.992, 0.993, 0.995] {
            vertices.extend(
                [Vertex {
                    clip_position: [0.0, 0.0, depth, 1.0],
                    ..Vertex::default()
                }; QUAD_VERTICES],
            );
        }
        let mut draws = Vec::new();
        append_ordered_ui(
            &mut draws,
            &vertices,
            0,
            12,
            (Some(font), AlphaMode::Opaque),
            None,
            |_| unreachable!(),
        )
        .unwrap();
        let solid = Some(DrawTexture::ScreenOverlay(None));
        let sprite = Some(DrawTexture::ScreenOverlay(Some(font)));
        let ranges: Vec<_> = draws
            .iter()
            .map(|draw| (draw.first_vertex, draw.vertex_count, draw.texture))
            .collect();
        assert_eq!(
            ranges,
            [
                (0, 6, solid),
                (12, 12, sprite),
                (6, 6, solid),
                (24, 6, sprite)
            ]
        );
    }

    #[test]
    fn shaped_runtime_ui_filters_outline_glyphs_only() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let project = Project::load(&root)?;
        let id = project.scene_index(Some("runtime-ui-shaped-text"))?;
        let extent = zeph_rhi::Extent {
            width: 960,
            height: 600,
        };
        let mut renderer = crate::SceneRenderer::new(&project, id)?;
        let mut textures = SceneTextureCache::default();
        let mut slots = zeph_rhi::TextureSlots::default();
        renderer.prepare_textures(&project, &mut textures, |_| Ok(slots.insert(())))?;
        renderer
            .frame(&project, extent, Duration::ZERO)?
            .with_textures(&textures, project.scenes[id].texture_id(), |frame| {
                frame.validate()?;
                let mut bitmap = 0;
                let mut outlined = 0;
                let mut last_depth = 0.0;
                for draw in frame.draws.iter().filter(|draw| draw.is_screen_overlay()) {
                    let start = draw.first_vertex as usize;
                    let end = start + draw.vertex_count as usize;
                    let vertices = &frame.vertices[start..end];
                    assert!(last_depth <= vertices[0].clip_position[2]);
                    last_depth = vertices.last().unwrap().clip_position[2];
                    if draw.raster_texture().is_none() {
                        continue;
                    }
                    let filtered = draw.filtered_overlay_texture().is_some();
                    assert!(
                        vertices
                            .iter()
                            .all(|vertex| is_shaped_glyph(vertex.uv[1]) == filtered)
                    );
                    assert_eq!(draw.alpha, AlphaMode::Blend);
                    if filtered {
                        outlined += vertices.len();
                    } else {
                        bitmap += vertices.len();
                    }
                }
                assert!(outlined > QUAD_VERTICES);
                assert_eq!(bitmap, "PAUSE".len() * QUAD_VERTICES);
                Ok(())
            })
    }

    #[test]
    fn blended_runtime_images_follow_ui_painter_order() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
        let project = Project::load(&root)?;
        let id = project.scene_index(Some("runtime-ui-images"))?;
        let mut renderer = crate::SceneRenderer::new(&project, id)?;
        let mut textures = SceneTextureCache::default();
        let mut slots = zeph_rhi::TextureSlots::default();
        renderer.prepare_textures(&project, &mut textures, |_| Ok(slots.insert(())))?;
        let extent = zeph_rhi::Extent {
            width: 960,
            height: 600,
        };
        renderer
            .frame(&project, extent, Duration::ZERO)?
            .with_textures(&textures, project.scenes[id].texture_id(), |frame| {
                frame.validate()?;
                let first_ui = frame.draws.iter().position(|draw| draw.is_screen_overlay());
                let (world, ui) = frame.draws.split_at(first_ui.expect("visible runtime UI"));
                assert!(!world.is_empty());
                assert!(ui.iter().all(|draw| draw.is_screen_overlay()));
                assert_eq!(
                    ui.iter()
                        .filter(|draw| draw.alpha == AlphaMode::Blend)
                        .count(),
                    1
                );
                assert!(ui.windows(2).all(|pair| {
                    let depth = |vertex: u32| frame.vertices[vertex as usize].clip_position[2];
                    depth(pair[0].first_vertex + pair[0].vertex_count - 1)
                        <= depth(pair[1].first_vertex)
                }));
                Ok(())
            })
    }
}
