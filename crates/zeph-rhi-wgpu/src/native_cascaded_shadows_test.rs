use anyhow::Result;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, LightingFrame, LightingUniforms, LightingVertex, Options,
    ShadowCascadeUniform,
};

use crate::{WgpuOffscreen, WgpuViewport, gpu_errors};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_cascaded_shadow_atlas_survives_scene_switch_and_viewport_resize() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let extent = Extent {
        width: 83,
        height: 45,
    };
    let mut offscreen = WgpuOffscreen::new_with_options(
        extent,
        Options {
            validation: true,
            anti_aliasing: AntiAliasing::Msaa4x,
            ..Default::default()
        },
    )?;
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let mut far_matrix = identity;
    far_matrix[3][2] = 0.5;
    let vertices = [[-0.8, -0.8], [0.8, -0.8], [0.8, 0.8], [-0.8, 0.8]];
    let vertices = [0, 1, 2, 0, 2, 3].map(|i| LightingVertex {
        position: [vertices[i][0], vertices[i][1], 0.25],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [1.0, 1.0, 1.0, 0.0],
        roughness: 0.5,
        emission: 0.0,
    });
    let base = LightingUniforms {
        camera_matrix: identity,
        light_matrix: identity,
        eye: [0.0, 0.0, 8.0, 1.0],
        sun: [0.0, 0.0, 1.0, 1.0],
        settings: [0.0, 0.0, 1.0, 0.0],
        local_light_count: [0; 4],
        local_lights: Default::default(),
        fog: Default::default(),
        bloom: [0.0; 4],
        grade: Default::default(),
        ao: Default::default(),
        view_depth: [0.0, 0.0, -1.0, 8.0],
        height_fog: Default::default(),
        shadow_cascades: Default::default(),
        local_shadows: Default::default(),
        sky_matrix: Default::default(),
        environment_irradiance: Default::default(),
    };
    let cascaded = LightingUniforms {
        shadow_cascades: ShadowCascadeUniform {
            far_matrix,
            depth: [3.0, 4.0, 9.0, 10.0],
            bias: [0.001, 0.001, 0.0, 0.0],
        },
        ..base
    };
    let empty = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: None,
        radiance_2d: None,
        visibility: None,
    };
    let frame = |uniforms| Frame {
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            vertices: &vertices,
            uniforms,
        }),
        ..empty
    };
    let pixel = |pixels: &[u8], x: usize, y: usize| {
        pixels.as_chunks::<4>().0[y * extent.width as usize + x]
    };
    let baseline = offscreen.draw_rgba8(frame(base))?;
    let atlas = offscreen.draw_rgba8(frame(cascaded))?;
    let near = pixel(&atlas, 20, 22);
    let far = pixel(&atlas, 62, 22);
    assert!(
        matches!(near, [136..=138, 136..=138, 136..=138, 255]),
        "{near:?}"
    );
    assert!(
        matches!(far, [224..=225, 224..=225, 224..=225, 255]),
        "{far:?}"
    );
    assert_eq!(pixel(&baseline, 41, 22), near);
    assert_eq!(offscreen.draw_rgba8(empty)?[0..4], [0, 0, 0, 255]);
    assert_eq!(offscreen.draw_rgba8(frame(base))?, baseline);
    assert_eq!(offscreen.draw_rgba8(frame(cascaded))?, atlas);

    let caster = vertices.map(|mut vertex| {
        vertex.position[2] = 0.375;
        vertex
    });
    let occluded = [vertices, caster].concat();
    for (depth, channel) in [(2.0, 1), (8.0, 2)] {
        let mut diagnostic = cascaded;
        diagnostic.settings[2] = 11.0;
        diagnostic.view_depth[3] = depth;
        // Shift the caster away from the receiver in the camera view only.
        diagnostic.camera_matrix[2][0] = 8.0;
        diagnostic.camera_matrix[3][0] = -2.0;
        let shadowed = offscreen.draw_rgba8(Frame {
            lighting: Some(LightingFrame {
                environment: None,
                radiance_3d: None,
                vertices: &occluded,
                uniforms: diagnostic,
            }),
            ..empty
        })?;
        let lit = offscreen.draw_rgba8(frame(diagnostic))?;
        let shadowed = pixel(&shadowed, 41, 22);
        let lit = pixel(&lit, 41, 22);
        assert!(
            shadowed[channel].saturating_add(35) < lit[channel],
            "depth {depth} shadowed {shadowed:?}, lit {lit:?}"
        );
    }

    let render = &offscreen.render;
    let mut viewport = WgpuViewport::new_with_anti_aliasing(
        &render.adapter,
        &render.device,
        &render.queue,
        extent,
        offscreen.anti_aliasing(),
    )?;
    let first = gpu_errors(
        &render.device,
        "submitting initial cascaded viewport",
        || viewport.draw_with_diagnostics(frame(cascaded), 1),
    )??;
    assert_eq!(first.shadow_cascades, 2);
    assert_eq!(first.draw_calls, 4);
    assert_eq!(first.vertices, Some(21));
    assert_eq!(
        first.passes,
        ["Directional shadow", "HDR shade", "HDR resolve"]
    );
    assert!(viewport.resize(Extent {
        width: 55,
        height: 31,
    })?);
    let (baseline, resized, without_lighting) =
        gpu_errors(&render.device, "submitting resized shadow viewport", || {
            Ok::<_, anyhow::Error>((
                viewport.draw_with_diagnostics(frame(base), 2)?,
                viewport.draw_with_diagnostics(frame(cascaded), 3)?,
                viewport.draw_with_diagnostics(empty, 4)?,
            ))
        })??;
    assert_eq!(baseline.shadow_cascades, 1);
    assert_eq!(baseline.draw_calls, 3);
    assert_eq!(baseline.vertices, Some(15));
    assert_eq!(resized.shadow_cascades, first.shadow_cascades);
    assert_eq!(resized.draw_calls, first.draw_calls);
    assert_eq!(resized.vertices, first.vertices);
    assert_eq!(without_lighting.shadow_cascades, 0);
    println!(
        "{} effective {}, near {near:?}, far {far:?}",
        offscreen.adapter_name(),
        offscreen.anti_aliasing().as_str(),
    );
    Ok(())
}
