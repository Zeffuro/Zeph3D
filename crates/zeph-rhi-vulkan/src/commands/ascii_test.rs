use zeph_rhi::{Draw, Options, Transition, ascii, graph::RenderGraph};

use crate::{
    ascii::{AsciiOutput, AsciiPass, CELL_FORMAT, cell_extent},
    image::Image,
    multisample::RasterTargets,
    pipeline::BasicPipelines,
};

use super::*;

#[test]
#[ignore = "requires a native Vulkan adapter with timestamps and validation on Windows"]
fn native_ascii_glyphs_match_cell_colors_and_crop_on_resize() -> Result<()> {
    let gpu = Rc::new(Gpu::new_headless(Options {
        gpu_timing: true,
        validation: cfg!(windows) || std::env::var_os("VK_LAYER_PATH").is_some(),
        ..Options::default()
    })?);
    let mut bindings = TextureBindings::new(gpu.clone())?;
    let pipelines = BasicPipelines::new(
        gpu.clone(),
        CELL_FORMAT.format,
        &bindings,
        AntiAliasing::Off,
    )?;
    let mut commands = Commands::new(gpu.clone(), true)?;
    let resources = TextureSlots::default();
    for (width, height) in [(16, 20), (19, 23)] {
        let extent = vk::Extent2D { width, height };
        let grid = cell_extent(extent, ascii::Source::Color);
        let raster = RasterTargets::new(gpu.clone(), grid, CELL_FORMAT.format, AntiAliasing::Off)?;
        let x = -1.0 + 2.0 / grid.width as f32;
        let y = 1.0 - 2.0 / grid.height as f32;
        let vertices = [
            [-1.0, 1.0],
            [x, 1.0],
            [x, y],
            [-1.0, 1.0],
            [x, y],
            [-1.0, y],
        ]
        .map(|[x, y]| Vertex {
            clip_position: [x, y, 0.5, 1.0],
            color: [0.0, 1.0, 0.0, 1.0],
            ..Vertex::default()
        });
        let frame = Frame {
            clear: [1.0; 4],
            vertices: &vertices,
            material_details: &[],
            material_uvs: &[],
            draws: &[Draw {
                first_vertex: 0,
                vertex_count: 6,
                texture: None,
                alpha: AlphaMode::Opaque,
            }],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        for format in [vk::Format::R8G8B8A8_SRGB, vk::Format::R8G8B8A8_UNORM] {
            let glyphs = AsciiPass::new(gpu.clone(), grid, format, ascii::Source::Color, None)?;
            let display = Image::new(
                gpu.clone(),
                extent,
                format,
                vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::COLOR_ATTACHMENT,
                subresource(vk::ImageAspectFlags::COLOR),
            )?;
            let readback = HostBuffer::new(
                gpu.clone(),
                (width * height * 4) as usize,
                vk::BufferUsageFlags::TRANSFER_DST,
                vk::MemoryPropertyFlags::HOST_CACHED,
            )?;
            let target = DrawTarget {
                overlay: None,
                extent: grid,
                format: CELL_FORMAT,
                color: glyphs.cells.handle,
                color_view: glyphs.cells.view,
                raster: &raster,
                pipelines: &pipelines,
                destination: Destination::Retain,
                ascii: Some(AsciiOutput {
                    image: display.handle,
                    view: display.view,
                    extent,
                    format: vk::SurfaceFormatKHR::default()
                        .format(format)
                        .color_space(vk::ColorSpaceKHR::SRGB_NONLINEAR),
                    pass: &glyphs,
                }),
            };
            for _ in 0..2 {
                commands.render(target, frame, &resources, &mut bindings, None)?;
                assert!(commands.elapsed_ns()?.is_some_and(|ns| ns > 0.0));
                let copy = DrawTarget {
                    extent,
                    color: display.handle,
                    color_view: display.view,
                    destination: Destination::Readback(&readback),
                    ascii: None,
                    ..target
                };
                let resource = RenderGraph::default().transient_resource(
                    "glyph display",
                    zeph_rhi::graph::ResourceKind::ColorTexture,
                );
                let transition = copy.image_transition(&Transition {
                    resource,
                    before: Some(Usage::ColorAttachment),
                    after: Usage::TransferSource,
                });
                commands.begin()?;
                unsafe {
                    gpu.device.cmd_pipeline_barrier2(
                        commands.command,
                        &vk::DependencyInfo::default().image_memory_barriers(&[transition]),
                    )
                };
                copy.copy_to_host(&gpu.device, commands.command);
                commands.submit(copy.destination)?;
                commands.wait()?;
                assert_glyphs(&readback.read()?, width);
            }
            gpu.check_validation()?;
            println!(
                "{width}x{height} {format:?} exact ASCII pixels on {}",
                gpu.name
            );
        }
    }
    Ok(())
}

fn assert_glyphs(image: &[u8], width: u32) {
    for (pixel, rgba) in image.as_chunks::<4>().0.iter().enumerate() {
        let x = pixel as u32 % width;
        let y = pixel as u32 / width;
        let (glyph, ink) = if x < ascii::CELL_WIDTH && y < ascii::CELL_HEIGHT {
            (6, [51, 255, 51, 255])
        } else {
            (9, [255; 4])
        };
        let (column, row) = (x % ascii::CELL_WIDTH, y % ascii::CELL_HEIGHT);
        let covered = (1..=5).contains(&column)
            && (1..=7).contains(&row)
            && ascii::GLYPHS[glyph][row as usize - 1] & (1 << (5 - column)) != 0;
        assert_eq!(
            *rgba,
            if covered { ink } else { ascii::BACKGROUND },
            "pixel {x},{y}"
        );
    }
}
