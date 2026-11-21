mod buffer;
mod lighting;
mod presentation;
mod slots;
mod texture;
mod texture_bindings;
mod visibility;

use anyhow::{Context, Result, ensure};
use bytemuck::{Pod, Zeroable};

pub use buffer::{BufferCopy, BufferDesc, BufferDevice, BufferHandle, BufferRole, BufferSlots};
pub use lighting::{
    ENVIRONMENT_HEIGHT, ENVIRONMENT_LAYERS, ENVIRONMENT_LEVELS, ENVIRONMENT_WIDTH, LIGHTING_SHADER,
    LightingFrame, LightingResource, LightingStage, LightingUniforms, LightingVertex,
    MAX_LIGHTING_VERTICES, SHADOW_SIZE, TONEMAP_SHADER, environment_bytes, lighting_resource,
    lighting_steps,
};
pub use presentation::{OffscreenStage, PresentationStage, offscreen_steps, presentation_steps};
pub use texture::{TextureFormat, TextureHandle, TextureSlots, TextureUpload};
pub use visibility::{
    VISIBILITY_INDICES, VISIBILITY_VERTICES, VisibilityFrame, VisibilityInstance, VisibilityView,
};
pub use zeph_render_graph::{ResourceId, Transition, Usage};

pub const SHADER: &str = include_str!("vertex_color.wgsl");
pub const TEXTURE_SHADER: &str = include_str!("texture.wgsl");
const ALBEDO: (&str, u32, u32) = texture_bindings::SLOTS[0];
const SAMPLER: (&str, u32, u32) = texture_bindings::SLOTS[1];
pub const TEXTURE_SET: u32 = ALBEDO.1;
pub const TEXTURE_BINDING: u32 = ALBEDO.2;
pub const SAMPLER_BINDING: u32 = SAMPLER.2;
const _: () = assert!(ALBEDO.1 == SAMPLER.1);
pub const MAX_VERTICES: usize = 4096;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct Vertex {
    pub clip_position: [f32; 4],
    pub color: [f32; 4],
    pub uv: [f32; 2],
    // The fourth lane selects normal visualization (-1), unlit (0), or PBR (1 + roughness).
    pub normal_roughness: [f32; 4],
    pub view_metallic: [f32; 4],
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
    pub vertices: &'a [Vertex],
    pub draws: &'a [Draw],
    pub lighting: Option<LightingFrame<'a>>,
    pub visibility: Option<VisibilityFrame<'a>>,
}

#[derive(Clone, Copy)]
pub struct Draw {
    pub first_vertex: u32,
    pub vertex_count: u32,
    pub texture: Option<TextureHandle>,
}

impl Frame<'_> {
    pub fn validate(&self) -> Result<()> {
        if let Some(visibility) = self.visibility {
            ensure!(
                self.lighting.is_none() && self.vertices.is_empty() && self.draws.is_empty(),
                "visibility and other draws need separate submissions"
            );
            ensure!(
                self.clear.iter().all(|value| (0.0..=1.0).contains(value)),
                "invalid visibility clear color"
            );
            return visibility.validate();
        }
        if let Some(lighting) = self.lighting {
            ensure!(
                self.vertices.is_empty() && self.draws.is_empty(),
                "lighting and basic draws need separate submissions"
            );
            ensure!(
                self.clear.iter().all(|value| (0.0..=1.0).contains(value)),
                "invalid linear lighting clear color"
            );
            return lighting.validate();
        }
        ensure!(
            self.vertices.len() <= MAX_VERTICES,
            "frame exceeds the vertex submission limit"
        );
        let mut end = 0_u32;
        for draw in self.draws {
            ensure!(
                draw.first_vertex == end
                    && draw.vertex_count != 0
                    && draw.vertex_count.is_multiple_of(3),
                "draws must cover consecutive nonempty triangle ranges"
            );
            end = end
                .checked_add(draw.vertex_count)
                .context("draw vertex range overflow")?;
        }
        ensure!(
            end as usize == self.vertices.len(),
            "draws must cover all vertices in the frame"
        );
        Ok(())
    }

    pub fn is_textured(&self) -> bool {
        self.draws.iter().any(|draw| draw.texture.is_some())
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AntiAliasing {
    #[default]
    Off,
    Msaa4x,
}

impl AntiAliasing {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Msaa4x => "msaa4x",
        }
    }
}

impl std::str::FromStr for AntiAliasing {
    type Err = &'static str;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "off" => Ok(Self::Off),
            "msaa4x" => Ok(Self::Msaa4x),
            _ => Err("expected off or msaa4x"),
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

pub trait Renderer {
    fn adapter_name(&self) -> &str;
    fn anti_aliasing(&self) -> AntiAliasing {
        AntiAliasing::Off
    }
    fn driver_info(&self) -> Option<&str> {
        None
    }
    fn resize(&mut self, extent: Extent);
    fn supports_texture_format(&self, format: TextureFormat) -> bool;
    fn upload_texture(&mut self, upload: TextureUpload<'_>) -> Result<TextureHandle>;
    fn unload_texture(&mut self, texture: TextureHandle) -> Result<()>;
    fn draw(&mut self, frame: Frame<'_>) -> Result<FrameStatus>;
    fn finish(self: Box<Self>) -> Result<()> {
        Ok(())
    }
}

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
        };
        let validate = |draws: &[Draw]| {
            Frame {
                clear: [0.0; 4],
                vertices: &vertices,
                draws,
                lighting: None,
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
}
