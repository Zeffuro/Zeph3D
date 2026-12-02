use anyhow::Result;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, Options, TemporalInput, TextureFormat, TextureHandle,
    TextureUpload, ascii,
};
use zeph_rhi_wgpu::WgpuOffscreen;

use crate::args::{Args, Backend};

pub(super) enum Offscreen {
    Wgpu(Box<WgpuOffscreen>),
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    Vulkan(Box<zeph_rhi_vulkan::VulkanOffscreen>),
}

impl Offscreen {
    pub fn for_args(args: &Args, extent: Extent) -> Result<Self> {
        if args.ray_shadows {
            return Ok(Self::Wgpu(Box::new(WgpuOffscreen::new_with_ray_shadows(
                extent,
                args.graphics,
            )?)));
        }
        let mut target = Self::open(args.backend, extent, args.graphics, None)?;
        if let (Some(force_dense), Self::Wgpu(wgpu)) =
            (args.visibility_upload_diagnostic, &mut target)
        {
            anyhow::ensure!(
                args.graphics.anti_aliasing == AntiAliasing::Off,
                "visibility upload diagnostics require AA off"
            );
            wgpu.diagnose_visibility_uploads(force_dense);
        }
        Ok(target)
    }

    pub fn report_ray_shadows(&self, args: &Args) {
        if args.ray_shadows {
            let status = if self.ray_shadows_active() {
                "active"
            } else {
                "raster fallback"
            };
            println!("Ray shadows: {status}");
        }
    }

    pub fn ray_shadows_active(&self) -> bool {
        matches!(self, Self::Wgpu(target) if target.ray_shadows_active())
    }

    pub fn renderer_prepare_time(&self) -> Option<std::time::Duration> {
        match self {
            Self::Wgpu(target) => target.renderer_prepare_time(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.renderer_prepare_time(),
        }
    }

    pub fn last_visibility_timings(&self) -> Option<[f64; 2]> {
        match self {
            Self::Wgpu(target) => target.last_visibility_timings(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(_) => None,
        }
    }

    pub fn record_upload_diagnostic(&self, scopes: &mut crate::timings::Scopes) -> Result<()> {
        let target = match self {
            Self::Wgpu(target) => target,
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(_) => return Ok(()),
        };
        if let Some((cpu, mode)) = target.visibility_upload_sample() {
            scopes.cpu_visibility_upload_ns = Some(cpu.as_nanos().try_into()?);
            scopes.visibility_upload = Some(mode);
        }
        if let Some((encode, complete)) = target.frame_completion_timings() {
            scopes.cpu_encode_submit_ns = Some(encode.as_nanos().try_into()?);
            scopes.cpu_timestamp_completion_ns = Some(complete.as_nanos().try_into()?);
        }
        Ok(())
    }

    pub fn new_with_ascii_source(
        backend: Backend,
        extent: Extent,
        options: Options,
        source: ascii::Source,
    ) -> Result<Self> {
        Self::open(backend, extent, options, Some(source))
    }

    fn open(
        backend: Backend,
        extent: Extent,
        options: Options,
        ascii: Option<ascii::Source>,
    ) -> Result<Self> {
        let target = match backend {
            Backend::Wgpu => Self::Wgpu(Box::new(match ascii {
                Some(source) => WgpuOffscreen::new_with_ascii_source(extent, options, source)?,
                None => WgpuOffscreen::new_with_options(extent, options)?,
            })),
            Backend::Vulkan => {
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                {
                    use zeph_rhi_vulkan::VulkanOffscreen;
                    Self::Vulkan(Box::new(match ascii {
                        Some(source) => {
                            VulkanOffscreen::new_with_ascii_source(extent, options, source)?
                        }
                        None => VulkanOffscreen::new_with_options(extent, options)?,
                    }))
                }
                #[cfg(not(any(target_os = "windows", target_os = "linux")))]
                anyhow::bail!(
                    "native Vulkan offscreen rendering is unavailable on this platform. Try --backend wgpu."
                );
            }
        };
        if options.anti_aliasing != AntiAliasing::Taa {
            report_anti_aliasing(options.anti_aliasing, target.anti_aliasing());
        }
        Ok(target)
    }

    pub fn anti_aliasing(&self) -> AntiAliasing {
        match self {
            Self::Wgpu(target) => target.anti_aliasing(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.anti_aliasing(),
        }
    }

    pub fn adapter_name(&self) -> &str {
        match self {
            Self::Wgpu(target) => target.adapter_name(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.adapter_name(),
        }
    }

    pub fn driver_info(&self) -> Option<&str> {
        match self {
            Self::Wgpu(target) => target.driver_info(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.driver_info(),
        }
    }

    pub fn supports_texture_format(&self, format: TextureFormat) -> bool {
        match self {
            Self::Wgpu(target) => target.supports_texture_format(format),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.supports_texture_format(format),
        }
    }

    pub fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>> {
        match self {
            Self::Wgpu(target) => target.upload_textures(uploads),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.upload_textures(uploads),
        }
    }

    pub fn begin_texture_upload(&mut self, upload: zeph_rhi::OwnedTextureUpload) -> Result<()> {
        match self {
            Self::Wgpu(target) => target.begin_texture_upload(upload),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.begin_texture_upload(upload),
        }
    }

    pub fn poll_texture_upload(&mut self) -> Result<Option<TextureHandle>> {
        match self {
            Self::Wgpu(target) => target.poll_texture_upload(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.poll_texture_upload(),
        }
    }

    pub fn unload_texture(&mut self, texture: TextureHandle) -> Result<()> {
        match self {
            Self::Wgpu(target) => target.unload_texture(texture),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.unload_texture(texture),
        }
    }

    pub fn draw_rgba8(&mut self, frame: Frame<'_>) -> Result<Vec<u8>> {
        match self {
            Self::Wgpu(target) => target.draw_rgba8(frame),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.draw_rgba8(frame),
        }
    }

    pub fn timed_frame(&mut self, frame: Frame<'_>) -> Result<f64> {
        match self {
            Self::Wgpu(target) => target.timed_frame(frame),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.timed_frame(frame),
        }
    }

    pub fn draw_with_temporal(
        &mut self,
        frame: Frame<'_>,
        input: Option<TemporalInput<'_>>,
        continuous: bool,
        read_pixels: bool,
    ) -> Result<(Option<Vec<u8>>, Option<u8>)> {
        match self {
            Self::Wgpu(target) => target.draw_with_temporal(frame, input, continuous, read_pixels),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(_) => anyhow::bail!("Temporal AA requires the wgpu renderer"),
        }
    }

    pub fn timed_frame_with_temporal(
        &mut self,
        frame: Frame<'_>,
        input: Option<TemporalInput<'_>>,
        continuous: bool,
    ) -> Result<(f64, Option<u8>)> {
        match self {
            Self::Wgpu(target) => target.timed_frame_with_temporal(frame, input, continuous),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(_) => anyhow::bail!("Temporal AA requires the wgpu renderer"),
        }
    }

    pub fn last_lighting_timings(&self) -> Option<[f64; zeph_rhi::LIGHTING_PASSES]> {
        match self {
            Self::Wgpu(target) => target.last_lighting_timings(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Vulkan(target) => target.last_lighting_timings(),
        }
    }

    pub fn record_lighting_timings(&self, scopes: &mut crate::timings::Scopes) {
        if let Self::Wgpu(target) = self
            && let Some(lighting) = target.last_temporal_lighting()
        {
            scopes.record_lighting(lighting);
        } else {
            scopes.gpu_lighting_pass_ns = self.last_lighting_timings();
        }
    }
}

pub(super) fn report_anti_aliasing(requested: AntiAliasing, effective: AntiAliasing) {
    if effective != requested {
        let scope = if requested == AntiAliasing::Taa {
            "this frame"
        } else {
            "this render target"
        };
        eprintln!(
            "Anti-aliasing set to {} because {} is unavailable for {scope}",
            effective.as_str(),
            requested.as_str(),
        );
    }
}

#[cfg(test)]
mod ascii_hud_tests;
#[cfg(test)]
mod project_shader_tests;

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use anyhow::Context;
    use zeph_render::{Project, SceneRenderer, SceneTextureCache};

    use super::*;

    #[test]
    #[ignore = "requires native graphics adapters"]
    fn contour_ascii_keeps_color_and_edge_direction_in_partial_cells() -> Result<()> {
        use zeph_rhi::{AlphaMode, Draw, Vertex};

        let extent = Extent {
            width: 27,
            height: 13,
        };
        let mut vertices = Vec::new();
        for (left, right, top, bottom) in
            [(-1.0, -1.0 / 3.0, 1.0, 0.0), (1.0 / 3.0, 1.0, 0.0, -1.0)]
        {
            vertices.extend(
                [
                    [left, top],
                    [right, top],
                    [right, bottom],
                    [left, top],
                    [right, bottom],
                    [left, bottom],
                ]
                .map(|[x, y]| Vertex {
                    clip_position: [x, y, 0.5, 1.0],
                    color: [0.0, 1.0, 0.0, 1.0],
                    ..Default::default()
                }),
            );
        }
        let frame = Frame {
            clear: [1.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            draws: &[Draw {
                first_vertex: 0,
                vertex_count: vertices.len() as u32,
                texture: None,
                alpha: AlphaMode::Opaque,
            }],
            material_details: &[],
            material_uvs: &[],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        for backend in [Backend::Wgpu, Backend::Vulkan] {
            if matches!(backend, Backend::Vulkan)
                && !cfg!(any(target_os = "windows", target_os = "linux"))
            {
                continue;
            }
            let mut target = Offscreen::new_with_ascii_source(
                backend,
                extent,
                Options {
                    validation: std::env::var_os("VK_LAYER_PATH").is_some(),
                    ..Default::default()
                },
                ascii::Source::Contour,
            )?;
            let image = target.draw_rgba8(frame)?;
            assert_eq!(image.len(), (extent.width * extent.height * 4) as usize);
            for (index, rgba) in image.as_chunks::<4>().0.iter().enumerate() {
                let x = index as u32 % extent.width;
                let y = index as u32 / extent.width;
                let cell = (x / 10, y / 10);
                let (column, row) = (x % 10, y % 10);
                let covered = (2..=8).contains(&column)
                    && (2..=8).contains(&row)
                    && match cell {
                        (0, 0) => column + row == 10,
                        (2, 0) => row == 5,
                        (1, 1) => column == 5,
                        (2, 1) => row == 2 && matches!(column, 2 | 5 | 8),
                        _ => column == 5 && matches!(row, 7 | 8),
                    };
                let green = matches!(cell, (0, 0) | (2, 1));
                assert_eq!(
                    *rgba,
                    match (covered, green) {
                        (true, true) => [42, 255, 42, 255],
                        (true, false) => [255, 42, 42, 255],
                        (false, true) => [7, 51, 13, 255],
                        (false, false) => [49, 9, 13, 255],
                    },
                    "{} pixel {x},{y}",
                    backend.name(),
                );
            }
            assert_eq!(target.draw_rgba8(frame)?, image);
            println!(
                "{} {} exact contour pixels",
                backend.name(),
                target.adapter_name()
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires a native graphics adapter with four-sample depth"]
    fn depth_ascii_matches_exact_glyphs_for_equal_color_and_partial_coverage() -> Result<()> {
        use zeph_rhi::{AlphaMode, Draw, Vertex, ascii};

        let extent = Extent {
            width: 31,
            height: 9,
        };
        let mut vertices = Vec::new();
        for (left, right, depth) in [(-1.0, -0.5, 0.005), (-0.5, 0.0, 0.5), (0.5, 0.625, 0.5)] {
            vertices.extend(
                [
                    [left, 1.0],
                    [right, 1.0],
                    [right, -1.0],
                    [left, 1.0],
                    [right, -1.0],
                    [left, -1.0],
                ]
                .map(|[x, y]| Vertex {
                    clip_position: [x, y, depth, 1.0],
                    color: [1.0; 4],
                    ..Default::default()
                }),
            );
        }
        let frame = Frame {
            clear: [1.0; 4],
            vertices: &vertices,
            draws: &[Draw {
                first_vertex: 0,
                vertex_count: vertices.len() as u32,
                texture: None,
                alpha: AlphaMode::Opaque,
            }],
            material_details: &[],
            material_uvs: &[],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        for backend in [Backend::Wgpu, Backend::Vulkan] {
            if matches!(backend, Backend::Vulkan)
                && !cfg!(any(target_os = "windows", target_os = "linux"))
            {
                continue;
            }
            for mode in [AntiAliasing::Off, AntiAliasing::Fxaa, AntiAliasing::Msaa4x] {
                let mut target = Offscreen::new_with_ascii_source(
                    backend,
                    extent,
                    Options {
                        anti_aliasing: mode,
                        validation: std::env::var_os("VK_LAYER_PATH").is_some(),
                        ..Default::default()
                    },
                    ascii::Source::Depth,
                )?;
                assert_eq!(target.anti_aliasing(), mode);
                let pixels = target.draw_rgba8(frame)?;
                assert_eq!(pixels.len(), (extent.width * extent.height * 4) as usize);
                for (index, rgba) in pixels.as_chunks::<4>().0.iter().enumerate() {
                    let x = index as u32 % extent.width;
                    let y = index as u32 / extent.width;
                    let glyphs = [2, 9, 0, if mode == AntiAliasing::Msaa4x { 9 } else { 0 }];
                    let glyph = glyphs[(x / ascii::CELL_WIDTH) as usize];
                    let column = x % ascii::CELL_WIDTH;
                    let ink = (1..=5).contains(&column)
                        && (1..=7).contains(&y)
                        && ascii::GLYPHS[glyph][y as usize - 1] & (1 << (5 - column)) != 0;
                    assert_eq!(
                        *rgba,
                        if ink { [255; 4] } else { ascii::BACKGROUND },
                        "{} {mode:?} at {x},{y}",
                        backend.name()
                    );
                }
                let clear = target.draw_rgba8(Frame {
                    vertices: &[],
                    draws: &[],
                    ..frame
                })?;
                assert!(
                    clear
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .all(|pixel| *pixel == ascii::BACKGROUND)
                );
                assert_eq!(target.draw_rgba8(frame)?, pixels);
                println!(
                    "{} {} {mode:?} passed",
                    backend.name(),
                    target.adapter_name()
                );
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires native wgpu GPU compute and timestamps"]
    fn cooked_showcase_gpu_visibility_matches_the_cpu_after_camera_motion() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let extent = crate::capture::CANVAS;
        let target = WgpuOffscreen::new_with_options(
            extent,
            Options {
                gpu_timing: true,
                ..Default::default()
            },
        )?;
        let mut textured_ids = None;
        for id in [
            "cooked-mesh-visibility",
            "indexed-textured-materials",
            "indexed-hdr-workshop",
        ] {
            let mut scene = SceneRenderer::new(&project, project.scene_index(Some(id))?)?;
            let mut handles = zeph_rhi::TextureSlots::default();
            let mut textures = SceneTextureCache::default();
            scene.prepare_textures(&project, &mut textures, |_| Ok(handles.insert(())))?;
            let sample = |scene: &mut SceneRenderer| {
                scene
                    .frame(&project, extent, Duration::ZERO)?
                    .with_textures(&textures, None, |frame| {
                        frame.validate()?;
                        assert_eq!(frame.lighting.is_some(), id == "indexed-hdr-workshop");
                        let batch = frame
                            .visibility
                            .context("missing showcase visibility batch")?;
                        let mesh = batch.mesh().context("missing cooked visibility mesh")?;
                        let mut expected = Vec::new();
                        batch.view.select(batch.instances(), &mut expected);
                        assert!(expected.len() * mesh.indices().len() > zeph_rhi::MAX_VERTICES);
                        assert!(expected.len() < batch.instances().len());
                        let measurement = target.measure_visibility(batch, 1, 1)?;
                        assert_eq!(expected, measurement.visible_ids, "{id}");
                        println!(
                            "{} | {id} | {}/{} candidate IDs agree",
                            target.adapter_name(),
                            expected.len(),
                            batch.instances().len()
                        );
                        Ok(expected)
                    })
            };
            let initial = sample(&mut scene)?;
            scene.orbit(0.35, -0.19);
            scene.zoom(-1.0);
            let moved = sample(&mut scene)?;
            assert_ne!(initial, moved);
            match id {
                "indexed-textured-materials" => textured_ids = Some((initial, moved)),
                "indexed-hdr-workshop" => assert_eq!(textured_ids, Some((initial, moved))),
                _ => {}
            }
        }
        Ok(())
    }
}
