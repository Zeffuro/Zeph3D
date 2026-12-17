pub mod ascii;
mod buffer;
mod frame_streams;
mod indexed_visibility;
mod latency;
mod lighting;
mod lighting_material;
mod mesh_upload;
mod motion_graph;
mod presentation;
pub mod project_surface;
pub mod radiance_2d;
pub mod radiance_3d;
pub mod radiance_geometry;
pub mod render_bench;
mod slots;
mod temporal;
mod terrain;
mod texture;
mod texture_bindings;
mod visibility;

use anyhow::{Context, Result, ensure};
use bytemuck::{Pod, Zeroable};
pub use zeph_render_graph as graph;

pub use buffer::{
    BufferCopy, BufferCopyBatch, BufferCopyRegion, BufferDesc, BufferDevice, BufferHandle,
    BufferRole, BufferSlots, BufferSubmission, BufferSubmissions,
};
pub use frame_streams::{VertexStream, VertexStreams};
pub use indexed_visibility::{IndexedShadeSubmission, IndexedVisibility, VisibilityComputeLimit};
pub use latency::{LatencyInput, ReflexMode, ReflexReport};
pub use terrain::{
    HDR_TERRAIN_SHADER, HDR_TERRAIN_SURFACE_SHADER, MAX_TERRAIN_PAINT_AXIS,
    STANDARD_TERRAIN_SAMPLING_SHADER, STANDARD_TERRAIN_SHADER, TerrainPaint, TerrainPaintUniforms,
};
mod visibility_inputs;
pub use lighting::{
    AoUniform, ENVIRONMENT_BRDF_SIZE, ENVIRONMENT_HEIGHT, ENVIRONMENT_LAYERS, ENVIRONMENT_LEVELS,
    ENVIRONMENT_WIDTH, FogUniform, GradeUniform, HDR_OVERLAY_SHADER, HDR_TEMPORAL_COMPOSE_PASS,
    HDR_TEMPORAL_DEPTH_COPY_PASS, HDR_TEMPORAL_LAYERS_PASS, HDR_TEMPORAL_RESOLVE_PASS,
    HdrTemporalInputs, HeightFogUniform, LIGHTING_BASE_SHADER, LIGHTING_PASSES, LIGHTING_SHADER,
    LOCAL_SHADOW_ATLAS_COLUMNS, LOCAL_SHADOW_ATLAS_ROWS, LOCAL_SHADOW_TILE_SIZE, LightingFrame,
    LightingInputs, LightingPlan, LightingResource, LightingStage, LightingTemporal,
    LightingUniforms, LightingVertex, LocalLightUniform, LocalShadowCache, LocalShadowUniform,
    LocalShadowUpdate, MAX_DECAL_MIP_RECTS, MAX_DECAL_TILES, MAX_LIGHTING_VERTICES,
    MAX_LOCAL_LIGHTS, MAX_LOCAL_SHADOW_FACES, MAX_MATERIAL_DECALS, MaterialDecalFrame,
    MaterialDecalProjector, MaterialDecalTiles, MaterialDecalUniform, SCREEN_EDGES_SHADER,
    SHADOW_SIZE, ScreenEdgeUniform, ShadowCascadeUniform, TONEMAP_SHADER, bloom_extent,
    cascade_tile_size, environment_brdf_bytes, environment_bytes, lighting_motion_plan,
    lighting_plan, lighting_plan_for_frame, lighting_plan_with_opaque_ao_depth,
    lighting_plan_with_visibility, lighting_resource, lighting_resource_for,
    lighting_resource_for_effects, lighting_resource_for_passes, lighting_resource_for_temporal,
    lighting_steps, lighting_steps_for, lighting_steps_for_effects, lighting_steps_for_passes,
    lighting_steps_for_temporal, lighting_steps_for_temporal_mode,
};
pub use lighting_material::LightingMaterialBindings;
pub use mesh_upload::{MeshUploadLayout, MeshUploadPlan, MeshUploadStage, mesh_upload_plan};
pub use motion_graph::{ClipMotionPlan, ClipMotionStage, MOTION_DISPLAY_PASS, clip_motion_plan};
pub use presentation::{
    FrameOutput, OffscreenStage, PresentationStage, RasterAa, RasterPlan, RasterStage,
    offscreen_steps, premultiplied_viewport_plan, presentation_steps, raster_plan,
    raster_plan_for_frame, raster_plan_with_visibility,
};
mod weighted_graph;
pub use temporal::{
    TEMPORAL_BLEND_PASSES, TEMPORAL_CULL_PASSES, TEMPORAL_PASSES, TEMPORAL_SAMPLES,
    TemporalIndexedHistory, TemporalPlan, TemporalStage, ldr_motion_plan,
    temporal_composition_steps, temporal_frame_steps, temporal_passes, temporal_plan,
    temporal_plan_for_frame, temporal_plan_with_visibility, temporal_steps,
    temporal_steps_with_blend,
};
pub use texture::{
    OwnedTextureUpload, TextureAddressMode, TextureFilter, TextureFormat, TextureHandle,
    TextureMipFilter, TextureSampler, TextureSlots, TextureUpload, TextureUploadPlan,
    TextureUploadStage, texture_upload_plan,
};
pub use visibility::{
    AuthoredVertexCopy, AuthoredVertexStream, INDEXED_SHADOW_TILES, IndexedBlend, IndexedBlendRun,
    IndexedShadowCasters, IndexedShadowCastersTile, IndexedTransparency, MAX_AUTHORED_DRAW_COUNT,
    MAX_AUTHORED_GROUPS, MAX_AUTHORED_INDEX_COUNT, MAX_AUTHORED_VERTEX_BYTES,
    MAX_INDEXED_BLEND_INSTANCES, MAX_RESIDENT_VISIBILITY_INSTANCES, MAX_VISIBILITY_MESH_GROUPS,
    ResidentVisibilityInstances, VISIBILITY_INDICES, VISIBILITY_VERTICES, VisibilityBasis,
    VisibilityBasisUpdate, VisibilityFrame, VisibilityGroupRanges, VisibilityInstance,
    VisibilityLod, VisibilityLodBins, VisibilityLodRanges, VisibilityLodView,
    VisibilityMaterialVertex, VisibilityMesh, VisibilityMotionPartition,
    VisibilityTranslationSource, VisibilityView,
};
pub use visibility_inputs::{
    BufferUpdate, FullShadowBuffer, IndexedFrameInputs, IndexedShadowInputs, VisibilityInputs,
};
pub use weighted_graph::WeightedResource;
pub use zeph_render_graph::{ResourceId, Transition, Usage};

pub const SHADER: &str = concat!(
    include_str!("../shaders/geometry/coverage.wgsl"),
    include_str!("../shaders/geometry/vertex_color.wgsl")
);
pub const MATERIAL_SHADER: &str = SHADER;
pub const PARTICLE_SHADER: &str = include_str!("../shaders/composition/particle.wgsl");
pub const HDR_WORLD_GUIDE_SHADER: &str =
    include_str!("../shaders/composition/hdr_world_guide.wgsl");
pub const HDR_WORLD_SPRITE_SHADER: &str = concat!(
    include_str!("../shaders/composition/sprite_outline.wgsl"),
    include_str!("../shaders/composition/hdr_world_sprite.wgsl")
);
pub const FXAA_SHADER: &str = include_str!("../shaders/post_process/fxaa.wgsl");
pub const VISIBILITY_MATERIAL_SHADER: &str = concat!(
    include_str!("../shaders/visibility/input.wgsl"),
    include_str!("../shaders/visibility/oit_accumulate.wgsl"),
    include_str!("../shaders/visibility/material.wgsl"),
);
pub const INDEXED_HDR_WGSL: &str = concat!(
    include_str!("../shaders/visibility/input.wgsl"),
    include_str!("../shaders/visibility/oit_accumulate.wgsl"),
    include_str!("../shaders/visibility/indexed_hdr.wgsl"),
);
pub const INDEXED_OIT_RESOLVE_WGSL: &str = concat!(
    include_str!("../shaders/visibility/oit_resolve.wgsl"),
    include_str!("../shaders/visibility/oit_resolve_single.wgsl"),
);
pub const INDEXED_OIT_RESOLVE_MSAA_WGSL: &str = concat!(
    include_str!("../shaders/visibility/oit_resolve.wgsl"),
    include_str!("../shaders/visibility/oit_resolve_msaa.wgsl"),
);
pub const TEXTURE_SHADER: &str = concat!(
    include_str!("../shaders/composition/glyph_outline.wgsl"),
    include_str!("../shaders/composition/sprite_outline.wgsl"),
    include_str!("../shaders/geometry/texture.wgsl")
);
const ALBEDO: (&str, u32, u32) = texture_bindings::SLOTS[0];
const SAMPLER: (&str, u32, u32) = texture_bindings::SLOTS[1];
pub const TEXTURE_SET: u32 = ALBEDO.1;
pub const TEXTURE_BINDING: u32 = ALBEDO.2;
pub const SAMPLER_BINDING: u32 = SAMPLER.2;
const _: () = assert!(ALBEDO.1 == SAMPLER.1);
pub const MAX_VERTICES: usize = 4096;
pub const MAX_UI_VERTICES: usize = 4096;
pub const MAX_FRAME_VERTICES: usize = MAX_VERTICES + MAX_UI_VERTICES;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct MotionVertex {
    pub current_clip: [f32; 4],
    pub previous_clip: [f32; 4],
    pub history_valid: u32,
}

#[derive(Clone, Copy)]
pub struct HdrMotion<'a> {
    /// Corresponds to LightingFrame::vertices.
    pub flat: &'a [MotionVertex],
    /// Corresponds to the world material prefix of Frame::vertices.
    pub materials: &'a [MotionVertex],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub clip_position: [f32; 4],
    pub color: [f32; 4],
    pub uv: [f32; 2],
    // The fourth lane selects normal visualization (-1), unlit (0), or PBR (1 + roughness).
    pub normal_roughness: [f32; 4],
    pub view_metallic: [f32; 4],
}

/// Marks UI glyph effects in the overlay vertex's view_metallic.w lane.
pub const UI_TEXT_EFFECT: f32 = 2.0;
/// Marks an outline quad with radius and pixel snapping in normal_roughness.xy and UV bounds in view_metallic.
pub const SPRITE_OUTLINE: f32 = -2.0;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct MaterialDetailVertex {
    pub tangent: [f32; 4],
    pub emissive_occlusion: [f32; 4],
    pub normal_scale: f32,
    pub alpha_cutoff: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct MaterialUvVertex {
    pub metallic_roughness: [f32; 2],
    pub normal: [f32; 2],
    pub occlusion: [f32; 2],
    pub emissive: [f32; 2],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Extent {
    pub width: u32,
    pub height: u32,
}

impl Extent {
    pub fn has_area(self) -> bool {
        self.width != 0 && self.height != 0
    }
}

#[derive(Clone, Copy)]
pub struct Frame<'a> {
    pub clear: [f32; 4],
    /// HDR materials store world positions. Billboards and overlays store clip positions.
    pub vertices: &'a [Vertex],
    /// In HDR frames the two material attribute arrays cover the world-material prefix.
    pub material_details: &'a [MaterialDetailVertex],
    pub material_uvs: &'a [MaterialUvVertex],
    /// Indexed material ranges when visibility is present, otherwise streamed vertex ranges.
    pub draws: &'a [Draw],
    pub lighting: Option<LightingFrame<'a>>,
    pub visibility: Option<VisibilityFrame<'a>>,
    pub radiance_2d: Option<radiance_2d::Lighting<'a>>,
    pub terrain: Option<TerrainPaint<'a>>,
    pub project_surfaces: &'a [project_surface::SurfaceDraw<'a>],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Draw {
    /// The start and count refer to indices for textured visibility submissions.
    pub first_vertex: u32,
    pub vertex_count: u32,
    pub texture: Option<DrawTexture>,
    pub alpha: AlphaMode,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AlphaMode {
    #[default]
    Opaque,
    Mask,
    Coverage,
    Blend,
}

impl AlphaMode {
    pub fn is_masked(self) -> bool {
        matches!(self, Self::Mask | Self::Coverage)
    }

    pub fn for_samples(self, samples: u32) -> Self {
        if self == Self::Coverage && samples != 4 {
            Self::Mask
        } else {
            self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrWorldSpriteMode {
    Opaque,
    Blend,
    Cutout,
}

impl HdrWorldSpriteMode {
    pub const ALL: [Self; 3] = [Self::Opaque, Self::Blend, Self::Cutout];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawTexture {
    /// An untextured, depth-tested guide in the linear HDR scene.
    WorldGuide,
    Sprite(TextureHandle),
    AtlasSprite(TextureHandle),
    /// A textured, depth-tested billboard before tone mapping.
    WorldSprite(TextureHandle),
    WorldCutoutSprite(TextureHandle),
    /// A cutout Sprite sampled at the atlas base mip.
    WorldAtlasSprite(TextureHandle),
    /// A runtime UI draw composited over the scene.
    ScreenOverlay(Option<TextureHandle>),
    /// A runtime UI coverage atlas sampled linearly at its base mip.
    FilteredScreenOverlay(TextureHandle),
    /// An opaque, untextured indexed HDR material with legacy or double-sided coverage.
    /// Other passes use the neutral white texture in their shared material layout.
    SolidMaterial {
        white: TextureHandle,
    },
    Material {
        base_color: TextureHandle,
        metallic_roughness: TextureHandle,
        samplers: [TextureSampler; 2],
        separate_uvs: bool,
    },
    DetailedMaterial {
        base_color: TextureHandle,
        metallic_roughness: TextureHandle,
        normal: TextureHandle,
        occlusion: TextureHandle,
        emissive: TextureHandle,
        samplers: [TextureSampler; 5],
        separate_uvs: bool,
    },
}

impl Draw {
    pub fn is_standard_world_blend(self) -> bool {
        self.alpha == AlphaMode::Blend && matches!(self.texture, Some(DrawTexture::Sprite(_)))
    }

    pub fn is_screen_overlay(self) -> bool {
        matches!(
            self.texture,
            Some(DrawTexture::ScreenOverlay(_) | DrawTexture::FilteredScreenOverlay(_))
        )
    }

    pub fn raster_texture(self) -> Option<DrawTexture> {
        match self.texture {
            Some(DrawTexture::ScreenOverlay(texture)) => texture.map(DrawTexture::Sprite),
            Some(
                DrawTexture::FilteredScreenOverlay(texture) | DrawTexture::AtlasSprite(texture),
            ) => Some(DrawTexture::Sprite(texture)),
            texture => texture,
        }
    }

    pub fn filtered_overlay_texture(&self) -> Option<TextureHandle> {
        match self.texture {
            Some(DrawTexture::FilteredScreenOverlay(texture)) => Some(texture),
            _ => None,
        }
    }

    pub fn sprite_sampler(&self) -> TextureSampler {
        if self.filtered_overlay_texture().is_some() {
            TextureSampler {
                mag_filter: TextureFilter::Linear,
                min_filter: TextureFilter::Linear,
                mip_filter: TextureMipFilter::None,
                ..TextureSampler::default()
            }
        } else if matches!(
            self.texture,
            Some(DrawTexture::AtlasSprite(_) | DrawTexture::WorldAtlasSprite(_))
        ) {
            TextureSampler {
                mip_filter: TextureMipFilter::None,
                ..TextureSampler::default()
            }
        } else {
            TextureSampler::default()
        }
    }

    pub fn custom_sprite_sampling(&self) -> Option<(TextureHandle, TextureSampler)> {
        match self.texture {
            Some(
                DrawTexture::AtlasSprite(texture)
                | DrawTexture::WorldAtlasSprite(texture)
                | DrawTexture::FilteredScreenOverlay(texture),
            ) => Some((texture, self.sprite_sampler())),
            _ => None,
        }
    }

    /// An untextured blend draw uses billboard UVs from 0 to 1 and straight linear vertex RGBA.
    pub fn is_particle(&self) -> bool {
        self.texture.is_none() && self.alpha == AlphaMode::Blend
    }

    pub fn is_hdr_overlay(&self) -> bool {
        matches!(
            (self.texture, self.alpha),
            (
                None | Some(
                    DrawTexture::Sprite(_)
                        | DrawTexture::ScreenOverlay(_)
                        | DrawTexture::FilteredScreenOverlay(_)
                ),
                AlphaMode::Opaque
            ) | (
                Some(DrawTexture::ScreenOverlay(Some(_)) | DrawTexture::FilteredScreenOverlay(_)),
                AlphaMode::Blend
            )
        )
    }

    pub fn is_hdr_world_guide(&self) -> bool {
        self.texture == Some(DrawTexture::WorldGuide) && self.alpha == AlphaMode::Opaque
    }

    pub fn hdr_world_sprite(&self) -> Option<TextureHandle> {
        match self.texture {
            Some(
                DrawTexture::WorldSprite(handle)
                | DrawTexture::WorldCutoutSprite(handle)
                | DrawTexture::WorldAtlasSprite(handle),
            ) => Some(handle),
            _ => None,
        }
    }

    pub fn hdr_world_sprite_mode(&self) -> Option<HdrWorldSpriteMode> {
        match self.texture {
            Some(DrawTexture::WorldSprite(_)) => Some(if self.alpha == AlphaMode::Blend {
                HdrWorldSpriteMode::Blend
            } else {
                HdrWorldSpriteMode::Opaque
            }),
            Some(DrawTexture::WorldCutoutSprite(_) | DrawTexture::WorldAtlasSprite(_)) => {
                Some(HdrWorldSpriteMode::Cutout)
            }
            _ => None,
        }
    }

    pub fn writes_hdr_composition_depth(&self) -> bool {
        self.alpha == AlphaMode::Opaque
            && (self.is_hdr_world_guide() || self.hdr_world_sprite().is_some())
    }

    pub fn has_separate_uvs(&self) -> bool {
        matches!(
            self.texture,
            Some(
                DrawTexture::Material {
                    separate_uvs: true,
                    ..
                } | DrawTexture::DetailedMaterial {
                    separate_uvs: true,
                    ..
                }
            )
        )
    }

    pub fn textures(&self) -> impl Iterator<Item = TextureHandle> {
        match self.texture {
            None | Some(DrawTexture::WorldGuide | DrawTexture::ScreenOverlay(None)) => [None; 5],
            Some(
                DrawTexture::Sprite(handle)
                | DrawTexture::AtlasSprite(handle)
                | DrawTexture::WorldSprite(handle)
                | DrawTexture::WorldCutoutSprite(handle)
                | DrawTexture::WorldAtlasSprite(handle)
                | DrawTexture::ScreenOverlay(Some(handle))
                | DrawTexture::FilteredScreenOverlay(handle)
                | DrawTexture::SolidMaterial { white: handle },
            ) => [Some(handle), None, None, None, None],
            Some(DrawTexture::Material {
                base_color,
                metallic_roughness,
                ..
            }) => [Some(base_color), Some(metallic_roughness), None, None, None],
            Some(DrawTexture::DetailedMaterial {
                base_color,
                metallic_roughness,
                normal,
                occlusion,
                emissive,
                ..
            }) => [base_color, metallic_roughness, normal, occlusion, emissive].map(Some),
        }
        .into_iter()
        .flatten()
    }
}

impl<'a> Frame<'a> {
    pub fn uses_3d_radiance(&self) -> bool {
        self.lighting.is_some_and(|lighting| {
            lighting.uses_3d_radiance()
                && lighting.radiance_3d.is_some_and(|plan| {
                    if self.visibility.is_some() {
                        !plan.indexed_lookup_words().is_empty()
                    } else {
                        plan.indexed_lookup_words().is_empty()
                            && plan.material_vertex_count() as usize <= self.vertices.len()
                    }
                })
        })
    }

    pub fn hdr_composition_draws(&self) -> &'a [Draw] {
        self.stream_draws()
    }

    pub fn stream_draws(&self) -> &'a [Draw] {
        self.visibility
            .map_or(self.draws, VisibilityFrame::stream_draws)
    }

    pub fn indexed_transparency(&self) -> IndexedTransparency {
        self.visibility
            .map_or(IndexedTransparency::Sorted, |visibility| {
                if visibility.transparency() == IndexedTransparency::Weighted
                    && self.lighting.is_none()
                    && visibility
                        .stream_draws()
                        .iter()
                        .any(|draw| draw.is_screen_overlay())
                {
                    // The MSAA HUD pass resolves the shared multisampled color attachment.
                    IndexedTransparency::Sorted
                } else {
                    visibility.transparency()
                }
            })
    }

    pub fn texture_handles(&self) -> impl Iterator<Item = TextureHandle> {
        self.draws
            .iter()
            .chain(
                self.visibility
                    .into_iter()
                    .flat_map(VisibilityFrame::stream_draws),
            )
            .flat_map(Draw::textures)
            .chain(
                self.terrain
                    .into_iter()
                    .flat_map(|terrain| terrain.textures),
            )
            .chain(
                self.lighting
                    .and_then(|lighting| lighting.material_decals)
                    .into_iter()
                    .flat_map(|decals| [decals.color_atlas, decals.data_atlas]),
            )
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_project_surfaces()?;
        if let Some(decals) = self.lighting.and_then(|lighting| lighting.material_decals) {
            decals.validate()?;
        }
        if let Some(terrain) = self.terrain {
            terrain.validate(self)?;
        }
        if let Some(radiance) = self.radiance_2d {
            radiance.validate()?;
            ensure!(
                self.lighting.is_none()
                    && self.visibility.is_none()
                    && self.draws.iter().all(|draw| draw.is_screen_overlay()
                        || matches!(draw.texture, Some(DrawTexture::Sprite(_)))
                            && draw.alpha == AlphaMode::Opaque),
                "2D radiance cascades require an LDR sprite canvas"
            );
        }
        ensure!(
            self.clear[3] == 1.0
                || self
                    .draws
                    .iter()
                    .all(|draw| draw.alpha != AlphaMode::Coverage),
            "alpha-to-coverage draws require an opaque background"
        );
        if let Some(visibility) = self.visibility {
            ensure!(
                self.clear.iter().all(|value| (0.0..=1.0).contains(value)),
                "invalid visibility clear color"
            );
            visibility.validate()?;
            visibility.validate_draws(self.draws)?;
            ensure!(
                self.draws.iter().all(|draw| !draw.is_solid_hdr_material()
                    || (self.lighting.is_some() && draw.alpha == AlphaMode::Opaque)),
                "solid materials require opaque indexed HDR draws"
            );
            let blended = self
                .draws
                .iter()
                .filter(|draw| draw.alpha == AlphaMode::Blend)
                .count();
            ensure!(
                blended == 0 || self.clear[3] == 1.0,
                "blended draws require an opaque background"
            );
            ensure!(
                visibility.blend_pairs(self.draws, blended) <= MAX_INDEXED_BLEND_INSTANCES,
                "indexed blend batch exceeds the {MAX_INDEXED_BLEND_INSTANCES} instance-range limit"
            );
            if let Some(lighting) = self.lighting {
                ensure!(
                    self.material_details.is_empty() && self.material_uvs.is_empty(),
                    "indexed HDR cannot include streamed material attributes"
                );
                ensure!(
                    visibility
                        .mesh()
                        .is_some_and(|mesh| mesh.material_vertex_count().is_some()),
                    "indexed HDR requires a cooked material mesh"
                );
                ensure!(
                    &lighting.uniforms.camera_matrix == visibility.view.clip_from_world(),
                    "indexed HDR lighting and visibility require the same camera"
                );
                lighting.validate()?;
                let overlay = visibility.stream_draws();
                ensure!(
                    overlay.iter().all(|draw| {
                        (draw.is_screen_overlay() && draw.is_hdr_overlay())
                            || (draw.alpha == AlphaMode::Opaque
                                && draw.hdr_world_sprite_mode() == Some(HdrWorldSpriteMode::Cutout))
                            || (draw.alpha == AlphaMode::Blend
                                && draw.hdr_world_sprite_mode() == Some(HdrWorldSpriteMode::Blend))
                    }),
                    "indexed HDR composition requires screen overlays or cutout or blended world sprites"
                );
                if !overlay.is_empty() || !self.vertices.is_empty() {
                    lighting_material::validate(
                        &Frame {
                            draws: overlay,
                            ..*self
                        },
                        0,
                    )?;
                }
            } else {
                let draws = visibility.stream_draws();
                ensure!(
                    visibility.mesh().is_some() || (draws.is_empty() && self.vertices.is_empty()),
                    "mixed indexed frames require a resident mesh"
                );
                ensure!(
                    draws.iter().all(|draw| {
                        draw.is_screen_overlay()
                            || draw.alpha == AlphaMode::Opaque
                            || draw.is_standard_world_blend()
                    }),
                    "mixed indexed frames require opaque streamed world draws or blended sprites"
                );
                let indexed_alpha = !draws.is_empty()
                    && (blended != 0
                        || self
                            .draws
                            .iter()
                            .any(|draw| draw.alpha == AlphaMode::Coverage));
                self.validate_standard_stream(draws, indexed_alpha)?;
            }
            return Ok(());
        }
        if let Some(lighting) = self.lighting {
            ensure!(
                self.clear.iter().all(|value| (0.0..=1.0).contains(value)),
                "invalid linear lighting clear color"
            );
            lighting_material::validate(self, lighting.vertices.len())?;
            ensure!(
                lighting.radiance_3d.is_none_or(|plan| plan.material_vertex_count() as usize <= self.vertices.len()),
                "3D radiance receiver map does not match the streamed material vertices"
            );
            return lighting.validate();
        }
        self.validate_standard_stream(self.draws, false)
    }

    fn validate_standard_stream(&self, draws: &[Draw], indexed_alpha: bool) -> Result<()> {
        ensure!(
            self.vertices.len() <= MAX_FRAME_VERTICES,
            "frame exceeds the vertex submission limit"
        );
        let (blended, alpha_coverage) =
            draws
                .iter()
                .fold((false, false), |(blend, coverage), draw| {
                    (
                        blend || draw.alpha == AlphaMode::Blend,
                        coverage || draw.alpha == AlphaMode::Coverage,
                    )
                });
        ensure!(
            !blended || self.clear[3] == 1.0,
            "blended draws require an opaque background"
        );
        let mut coverage = if blended {
            Some([0_u64; (MAX_FRAME_VERTICES / 3).div_ceil(64)])
        } else {
            None
        };
        let mut covered = 0_u32;
        let mut ui_vertices = 0;
        let mut detailed = false;
        let mut separate_uvs = false;
        for draw in draws {
            ensure!(
                draw.texture != Some(DrawTexture::WorldGuide)
                    && draw.hdr_world_sprite().is_none()
                    && !draw.is_solid_hdr_material(),
                "world guides, HDR world sprites and solid materials require HDR"
            );
            ensure!(
                draw.first_vertex.is_multiple_of(3)
                    && draw.vertex_count != 0
                    && draw.vertex_count.is_multiple_of(3),
                "draws must cover nonempty triangle ranges"
            );
            let end = draw
                .first_vertex
                .checked_add(draw.vertex_count)
                .context("draw vertex range overflow")?;
            ensure!(
                end as usize <= self.vertices.len(),
                "draw range exceeds the vertex stream"
            );
            if let Some(coverage) = &mut coverage {
                ensure!(
                    include_triangles(coverage, draw.first_vertex / 3, end / 3),
                    "overlapping draw vertex ranges"
                );
            } else {
                ensure!(
                    draw.first_vertex == covered,
                    "draws must cover consecutive triangle ranges"
                );
            }
            if (blended || alpha_coverage || (indexed_alpha && !draw.is_screen_overlay()))
                && draw.raster_texture().is_none()
                && draw.alpha == AlphaMode::Opaque
            {
                ensure!(
                    self.vertices[draw.first_vertex as usize..end as usize]
                        .iter()
                        .all(|vertex| vertex.color[3] == 1.0),
                    "colored draws must have opaque vertex alpha with blending or alpha-to-coverage"
                );
            }
            ensure!(
                draw.alpha == AlphaMode::Opaque
                    || draw.is_particle()
                    || (draw.alpha == AlphaMode::Blend
                        && matches!(draw.raster_texture(), Some(DrawTexture::Sprite(_))))
                    || matches!(
                        draw.texture,
                        Some(DrawTexture::Material { .. } | DrawTexture::DetailedMaterial { .. })
                    ),
                "unsupported alpha mode for draw texture"
            );
            detailed |= draw.alpha.is_masked()
                || matches!(draw.texture, Some(DrawTexture::DetailedMaterial { .. }));
            separate_uvs |= draw.has_separate_uvs();
            covered += draw.vertex_count;
            if draw.is_screen_overlay() {
                ui_vertices += draw.vertex_count as usize;
            }
        }
        let expected_details = if detailed { self.vertices.len() } else { 0 };
        ensure!(
            self.material_details.len() == expected_details,
            "material detail vertices must cover the frame when detailed materials are drawn"
        );
        let expected_uvs = if separate_uvs { self.vertices.len() } else { 0 };
        ensure!(
            self.material_uvs.len() == expected_uvs,
            "material UV vertices must match the frame when separate UVs are drawn"
        );
        ensure!(
            covered as usize == self.vertices.len(),
            "draws must cover all vertices in the frame"
        );
        validate_stream_vertex_budget(self.vertices.len(), ui_vertices)
    }

    pub fn is_textured(&self) -> bool {
        self.draws
            .iter()
            .any(|draw| draw.raster_texture().is_some())
            || (self.visibility.is_some()
                && self
                    .stream_draws()
                    .iter()
                    .any(|draw| draw.raster_texture().is_some()))
    }

    pub fn with_cpu_visibility<T>(self, draw: impl FnOnce(Frame<'_>) -> Result<T>) -> Result<T> {
        if let Some(visibility) = self.visibility {
            self.validate()?;
            visibility.with_cpu_draw(self.clear, draw)
        } else {
            draw(self)
        }
    }
}

fn validate_stream_vertex_budget(vertices: usize, ui_vertices: usize) -> Result<()> {
    ensure!(
        vertices - ui_vertices <= MAX_VERTICES,
        "world exceeds the vertex submission limit"
    );
    ensure!(
        ui_vertices <= MAX_UI_VERTICES,
        "runtime UI exceeds the vertex submission limit"
    );
    Ok(())
}

fn include_triangles(coverage: &mut [u64], first: u32, end: u32) -> bool {
    let first = first as usize;
    let last = (end - 1) as usize;
    let first_word = first / 64;
    let last_word = last / 64;
    for (offset, word) in coverage[first_word..=last_word].iter_mut().enumerate() {
        let low = if offset == 0 {
            u64::MAX << (first % 64)
        } else {
            u64::MAX
        };
        let high = if first_word + offset == last_word {
            u64::MAX >> (63 - (last % 64))
        } else {
            u64::MAX
        };
        let mask = low & high;
        if *word & mask != 0 {
            return false;
        }
        *word |= mask;
    }
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AntiAliasing {
    #[default]
    Off,
    Msaa4x,
    Fxaa,
    Taa,
}

impl AntiAliasing {
    pub const SPATIAL: [Self; 3] = [Self::Off, Self::Msaa4x, Self::Fxaa];
    pub const ALL: [Self; 4] = [Self::Off, Self::Msaa4x, Self::Fxaa, Self::Taa];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Msaa4x => "msaa4x",
            Self::Fxaa => "fxaa",
            Self::Taa => "taa",
        }
    }
}

impl std::str::FromStr for AntiAliasing {
    type Err = &'static str;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "msaa4x" => Ok(Self::Msaa4x),
            "fxaa" => Ok(Self::Fxaa),
            "taa" => Ok(Self::Taa),
            _ => Err("expected off, msaa4x, fxaa or taa"),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Options {
    pub gpu_timing: bool,
    pub validation: bool,
    pub anti_aliasing: AntiAliasing,
}

#[derive(Debug)]
pub enum FrameStatus {
    Skipped,
    Presented { gpu_ns: Option<f64> },
}

#[derive(Clone, Copy, Debug)]
pub struct SurfaceCpuTimings {
    pub acquire_ns: u64,
    pub prepare_ns: u64,
    pub encode_ns: u64,
    pub submit_ns: u64,
    pub present_ns: u64,
    pub timestamp_completion_ns: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct PresentedLightingTimings {
    pub surface_cpu: Option<SurfaceCpuTimings>,
    pub indexed_visibility: Option<IndexedVisibility>,
    pub viewport_ns: Option<f64>,
    pub lighting_pass_ns: [f64; LIGHTING_PASSES],
    pub lighting_pass_active: [bool; LIGHTING_PASSES],
    pub visibility_compute_ns: Option<f64>,
}

pub const SCREEN_OVERLAY_SHADER: &str = include_str!("../shaders/composition/screen_overlay.wgsl");
pub const MAX_SCREEN_OVERLAY_VERTICES: usize = 49_152;

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct ScreenVertex {
    pub clip: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Clone, Copy)]
pub enum TemporalInput<'a> {
    Clip(&'a [MotionVertex]),
    Hdr(HdrMotion<'a>),
}

pub trait Renderer {
    fn adapter_name(&self) -> &str;
    fn vsync_enabled(&self) -> bool {
        true
    }
    fn vsync_off_unavailable(&self) -> Option<&'static str> {
        Some("Immediate presentation unavailable")
    }
    fn set_vsync(&mut self, _enabled: bool) {}
    fn anti_aliasing(&self) -> AntiAliasing {
        AntiAliasing::Off
    }
    fn supports_msaa4x(&self) -> bool {
        self.anti_aliasing() == AntiAliasing::Msaa4x
    }
    fn upscaling_active(&self) -> bool {
        false
    }
    fn reflex_mode(&self) -> ReflexMode {
        ReflexMode::Off
    }
    fn latency_message(&self) -> Option<u32> {
        None
    }
    fn begin_latency_frame(&mut self, _input: LatencyInput) -> Result<()> {
        Ok(())
    }
    fn reflex_report(&self) -> Option<ReflexReport> {
        None
    }
    fn generated_frames(&self) -> Option<u64> {
        None
    }
    fn set_frame_generation_allowed(&mut self, _allowed: bool) {}
    fn last_gameplay_frame_generated(&self) -> Option<bool> {
        None
    }
    fn driver_info(&self) -> Option<&str> {
        None
    }
    fn presented_lighting_timings(&self) -> Option<PresentedLightingTimings> {
        None
    }
    fn resize(&mut self, extent: Extent);
    fn supports_texture_format(&self, format: TextureFormat) -> bool;
    fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle>;
    /// Returns handles in source order after uploading the whole batch.
    fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>> {
        match uploads {
            [] => Ok(Vec::new()),
            [upload] => Ok(vec![self.upload_texture(*upload)?]),
            _ => anyhow::bail!("renderer does not support texture upload batches"),
        }
    }
    fn unload_texture(&mut self, texture: TextureHandle) -> Result<()>;
    /// Starts one replacement while the current texture remains available for drawing.
    fn begin_texture_upload(&mut self, _upload: OwnedTextureUpload) -> Result<()> {
        anyhow::bail!("renderer does not support queued texture uploads")
    }
    /// Publishes a completed upload once, without waiting for the transfer.
    fn poll_texture_upload(&mut self) -> Result<Option<TextureHandle>> {
        Ok(None)
    }
    /// Drains and discards an accepted upload without publishing a handle.
    fn discard_texture_upload(&mut self) -> Result<()> {
        Ok(())
    }
    /// Waits for submitted draws before releasing and reusing a scene's texture budget.
    fn wait_for_texture_work(&mut self) -> Result<()> {
        anyhow::bail!("renderer cannot retire submitted texture work")
    }
    /// Replaces the diagnostic triangles drawn after scene composition.
    fn set_screen_overlay(&mut self, vertices: &[ScreenVertex]) -> Result<()> {
        anyhow::ensure!(vertices.is_empty(), "renderer has no screen overlay");
        Ok(())
    }
    fn draw(&mut self, frame: Frame<'_>) -> Result<FrameStatus>;
    /// Returns the temporal history length when this frame used temporal AA.
    fn draw_with_temporal(
        &mut self,
        frame: Frame<'_>,
        _input: Option<TemporalInput<'_>>,
        _continuous: bool,
    ) -> Result<(FrameStatus, Option<u8>)> {
        Ok((self.draw(frame)?, None))
    }
    fn finish(self: Box<Self>) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod stream_budget_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_draws_partition_consecutive_triangles() -> Result<()> {
        let vertices = [Vertex::default(); 6];
        let draw = |first_vertex, vertex_count| Draw {
            first_vertex,
            vertex_count,
            texture: None,
            alpha: AlphaMode::Opaque,
        };
        let validate = |draws: &[Draw]| {
            Frame {
                clear: [0.0; 4],
                vertices: &vertices,
                material_details: &[],
                material_uvs: &[],
                draws,
                lighting: None,
                project_surfaces: &[],
                terrain: None,
                radiance_2d: None,
                visibility: None,
            }
            .validate()
        };
        validate(&[draw(0, 3), draw(3, 3)])?;
        for invalid in [
            [draw(0, 3), draw(0, 3)],
            [draw(0, 2), draw(2, 4)],
            [draw(0, 3), draw(3, 0)],
        ] {
            assert!(validate(&invalid).is_err());
        }
        assert!(validate(&[]).is_err());
        Ok(())
    }

    #[test]
    fn alpha_draws_allow_reordered_coverage_without_overlap() -> Result<()> {
        let texture = TextureSlots::default().insert(());
        let vertices = [Vertex {
            color: [1.0; 4],
            ..Default::default()
        }; 6];
        let blend = Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: Some(DrawTexture::Material {
                base_color: texture,
                metallic_roughness: texture,
                samplers: Default::default(),
                separate_uvs: false,
            }),
            alpha: AlphaMode::Blend,
        };
        let solid = Draw {
            first_vertex: 3,
            vertex_count: 3,
            texture: None,
            alpha: AlphaMode::Opaque,
        };
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            material_details: &[],
            material_uvs: &[],
            draws: &[solid, blend],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        frame.validate()?;
        assert!(
            Frame {
                draws: &[
                    solid,
                    Draw {
                        first_vertex: 3,
                        ..blend
                    }
                ],
                ..frame
            }
            .validate()
            .is_err()
        );
        assert!(
            Frame {
                clear: [0.0; 4],
                ..frame
            }
            .validate()
            .is_err()
        );
        let mask = Draw {
            alpha: AlphaMode::Mask,
            ..blend
        };
        let mask_frame = Frame {
            draws: &[mask, solid],
            ..frame
        };
        assert!(mask_frame.validate().is_err());
        let detailed = Frame {
            material_details: &[MaterialDetailVertex::default(); 6],
            material_uvs: &[],
            ..mask_frame
        };
        detailed.validate()?;
        let coverage = Frame {
            draws: &[
                Draw {
                    alpha: AlphaMode::Coverage,
                    ..mask
                },
                solid,
            ],
            ..detailed
        };
        coverage.validate()?;
        assert!(
            Frame {
                clear: [0.0; 4],
                ..coverage
            }
            .validate()
            .is_err()
        );
        let mut transparent = vertices;
        transparent[3].color[3] = 0.5;
        assert!(
            Frame {
                vertices: &transparent,
                ..coverage
            }
            .validate()
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn particles_allow_translucent_vertices_in_an_opaque_frame() -> Result<()> {
        let translucent = Vertex {
            color: [1.0, 0.3, 0.0, 0.5],
            ..Default::default()
        };
        let opaque = Vertex {
            color: [1.0; 4],
            ..Default::default()
        };
        let mut vertices = [opaque; 6];
        vertices[..3].fill(translucent);
        let particle = Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: None,
            alpha: AlphaMode::Blend,
        };
        let solid = Draw {
            first_vertex: 3,
            alpha: AlphaMode::Opaque,
            ..particle
        };
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            material_details: &[],
            material_uvs: &[],
            draws: &[solid, particle],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        frame.validate()?;
        assert!(!frame.is_textured());
        let rejected = [
            [
                solid,
                Draw {
                    first_vertex: 3,
                    ..particle
                },
            ],
            [
                Draw {
                    first_vertex: 0,
                    ..solid
                },
                Draw {
                    first_vertex: 3,
                    ..particle
                },
            ],
        ];
        for draws in &rejected {
            assert!(Frame { draws, ..frame }.validate().is_err());
        }
        assert!(
            Frame {
                material_details: &[MaterialDetailVertex::default(); 6],
                material_uvs: &[],
                draws: &[
                    Draw {
                        alpha: AlphaMode::Mask,
                        ..particle
                    },
                    solid
                ],
                ..frame
            }
            .validate()
            .is_err()
        );
        Ok(())
    }
}
