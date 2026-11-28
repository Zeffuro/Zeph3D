use zeph_rhi::graph::CompiledGraph;

use super::*;

#[test]
#[ignore = "requires a native wgpu adapter with 4x MSAA"]
fn native_opaque_ao_depth_preserves_color_across_fallback_and_resize() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut viewport =
        WgpuViewport::new_with_anti_aliasing(&adapter, &device, &queue, EXTENT, AntiAliasing::Off)?;
    let geometry = [
        world_quad([-0.8, -0.8, 0.8, 0.8], 0.2, BLUE),
        world_quad([-0.55, -0.55, 0.55, 0.55], 0.75, RED),
        world_quad([-0.55, -0.55, 0.55, 0.55], 0.75, [0.0, 1.0, 0.0, 1.0]),
    ]
    .concat();
    let mut frame = world(&geometry);
    frame.lighting.as_mut().unwrap().uniforms.ao.settings = [0.9, 1.0, 0.0, 0.0];
    let guide = draw_quad([1.25, -0.6, 1.5, 0.6], 0.9, RED);
    let guide_draw = [Draw {
        first_vertex: 0,
        vertex_count: 6,
        texture: Some(DrawTexture::WorldGuide),
        alpha: AlphaMode::Opaque,
    }];
    let fallback = Frame {
        vertices: &guide,
        draws: &guide_draw,
        ..frame
    };
    let draw = |viewport: &mut WgpuViewport, frame, enabled| -> Result<_> {
        let submission = viewport.draw_with_diagnostics(frame, 1)?;
        assert_eq!(samples_ao_depth(submission.graph.unwrap()), enabled);
        display(viewport)
    };

    let opaque = draw(&mut viewport, frame, true)?;
    assert_eq!(opaque, draw(&mut viewport, fallback, false)?);
    assert_eq!(opaque, draw(&mut viewport, frame, true)?);
    let center = pixel(&opaque, EXTENT, [32, 32]);
    assert!(center[0] > center[1] && center[0] > center[2]);

    viewport.set_ascii(true)?;
    draw(&mut viewport, frame, false)?;
    viewport.set_ascii(false)?;
    assert_eq!(opaque, draw(&mut viewport, frame, true)?);
    let taa = submit(&mut viewport, frame, false)?;
    assert!(!samples_ao_depth(taa.diagnostics.unwrap().graph.unwrap()));

    draw(&mut viewport, frame, true)?;
    let empty = Frame {
        lighting: Some(LightingFrame {
            vertices: &[],
            ..frame.lighting.unwrap()
        }),
        ..frame
    };
    draw(&mut viewport, empty, false)?;
    draw(&mut viewport, frame, true)?;
    let mut no_ao = frame;
    no_ao.lighting.as_mut().unwrap().uniforms.ao.settings[1] = 0.0;
    draw(&mut viewport, no_ao, false)?;

    assert!(viewport.resize(Extent {
        width: 85,
        height: 77
    })?);
    draw(&mut viewport, no_ao, false)?;
    let resized = draw(&mut viewport, frame, true)?;
    assert_eq!(resized, draw(&mut viewport, fallback, false)?);
    assert_eq!(resized, draw(&mut viewport, frame, true)?);

    for aa in [AntiAliasing::Fxaa, AntiAliasing::Msaa4x] {
        let mut viewport =
            WgpuViewport::new_with_anti_aliasing(&adapter, &device, &queue, EXTENT, aa)?;
        assert_eq!(viewport.anti_aliasing(), aa);
        draw(&mut viewport, frame, false)?;
    }
    println!(
        "{}: opaque AO depth parity and fallback passed",
        adapter.get_info().name
    );
    Ok(())
}

pub(super) fn samples_ao_depth(graph: &CompiledGraph) -> bool {
    graph
        .passes()
        .iter()
        .find(|pass| pass.name() == "shade in linear HDR")
        .unwrap()
        .reads()
        .iter()
        .any(|&(id, usage)| {
            usage == Usage::Sampled && graph.resource(id).unwrap().name() == "AO depth"
        })
}
