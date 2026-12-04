use anyhow::Result;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, LightingFrame, LightingUniforms, LightingVertex,
    LocalLightUniform, MAX_LOCAL_LIGHTS, Options,
};

use crate::{WgpuOffscreen, WgpuViewport, gpu_errors};

const SIZE: Extent = Extent {
    width: 65,
    height: 33,
};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_local_lights_resolve_range_cones_and_debug_views() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = WgpuOffscreen::new_with_options(
            SIZE,
            Options {
                anti_aliasing,
                validation: true,
                gpu_timing: true,
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        check_lights(&mut target)?;
    }
    Ok(())
}

fn check_lights(target: &mut WgpuOffscreen) -> Result<()> {
    let vertices = [
        [-0.95, -0.8],
        [0.95, -0.8],
        [0.95, 0.8],
        [-0.95, -0.8],
        [0.95, 0.8],
        [-0.95, 0.8],
    ]
    .map(|[x, y]| LightingVertex {
        position: [x, y, 0.35],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.6, 0.6, 0.6, 0.0],
        roughness: 0.5,
        emission: 0.0,
    });
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let point = LocalLightUniform {
        position_range: [0.0, 0.0, 0.85, 0.9],
        color_intensity: [1.0, 0.0, 0.0, 1.0],
        ..Default::default()
    };
    let mut uniforms = LightingUniforms {
        camera_matrix: identity,
        light_matrix: identity,
        eye: [0.0, 0.0, 1.0, 1.0],
        sun: [0.0, 0.0, 1.0, 1.0],
        settings: [0.0, 0.0, 0.0, 0.0],
        local_light_count: [0; 4],
        local_lights: Default::default(),
        fog: Default::default(),
        bloom: [0.0; 4],
        grade: Default::default(),
        ao: Default::default(),
        view_depth: [0.0; 4],
        height_fog: Default::default(),
        shadow_cascades: Default::default(),
        local_shadows: Default::default(),
        sky_matrix: Default::default(),
        environment_irradiance: Default::default(),
        grade_ranges: Default::default(),
        screen_edges: Default::default(),
    };
    let frame = |uniforms| Frame {
        clear: [0.01, 0.02, 0.03, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            vertices: &vertices,
            uniforms,
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let mut render = |uniforms| target.draw_rgba8(frame(uniforms));
    let pixel = |pixels: &[u8], x| {
        let index = ((SIZE.height / 2 * SIZE.width + x) * 4) as usize;
        <[u8; 4]>::try_from(&pixels[index..index + 4]).unwrap()
    };
    let black = [0, 0, 0, 255];
    let basic = render(uniforms)?;
    uniforms.local_lights[0] = point;
    assert_eq!(render(uniforms)?, basic);
    uniforms.local_light_count[0] = 1;
    assert_ne!(render(uniforms)?, basic);

    uniforms.settings[2] = 4.0;
    let ibl = render(uniforms)?;
    uniforms.local_light_count[0] = 0;
    assert_eq!(render(uniforms)?, ibl);
    uniforms.settings[2] = 5.0;
    assert!(
        render(uniforms)?
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| *p == black)
    );

    uniforms.local_light_count[0] = 1;
    let lit_point = render(uniforms)?;
    let center = pixel(&lit_point, 32);
    let middle = pixel(&lit_point, 43);
    let edge = pixel(&lit_point, 54);
    assert!(center[0] > middle[0] && middle[0] > edge[0] && edge[0] > 0);
    assert_eq!(center[1..], black[1..]);
    assert_eq!(pixel(&lit_point, 58), black);
    assert_eq!(pixel(&lit_point, 64), black);

    uniforms.local_lights[0] = LocalLightUniform {
        direction_inner_cos: [0.0, 0.0, -1.0, 0.94],
        cone: [0.65, 1.0, 0.0, 0.0],
        ..point
    };
    let lit_spot = render(uniforms)?;
    let penumbra = pixel(&lit_spot, 43);
    assert_eq!(pixel(&lit_spot, 32), center);
    assert!(penumbra[0] > 0 && penumbra[0] < middle[0]);
    assert_eq!(pixel(&lit_spot, 54), black);
    uniforms.local_lights[0].direction_inner_cos[2] = 1.0;
    assert!(
        render(uniforms)?
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| *p == black)
    );

    uniforms.local_light_count[0] = MAX_LOCAL_LIGHTS as u32;
    uniforms.local_lights.fill(LocalLightUniform {
        color_intensity: [0.0; 4],
        ..point
    });
    uniforms.local_lights[MAX_LOCAL_LIGHTS - 1] = LocalLightUniform {
        color_intensity: [0.0, 0.0, 1.0, 1.0],
        ..point
    };
    assert_eq!(pixel(&render(uniforms)?, 32), [0, 0, center[0], 255]);
    let timings = target.last_lighting_timings().unwrap();
    assert!(timings.iter().all(|ns| ns.is_finite() && *ns >= 0.0));
    println!(
        "{} {} local-only probes: point {center:?} {middle:?} {edge:?}, spot penumbra {penumbra:?}; pass timings (ns) {timings:?}",
        target.adapter_name(),
        target.anti_aliasing().as_str(),
    );
    check_viewport(target, frame(uniforms))
}

fn check_viewport(target: &WgpuOffscreen, frame: Frame<'_>) -> Result<()> {
    let render = &target.render;
    let mut viewport = WgpuViewport::new_with_anti_aliasing(
        &render.adapter,
        &render.device,
        &render.queue,
        SIZE,
        target.anti_aliasing(),
    )?;
    let resized = Extent {
        width: 81,
        height: 43,
    };
    for (sample, extent) in [SIZE, resized].into_iter().enumerate() {
        assert_eq!(viewport.resize(extent)?, extent != SIZE);
        assert_eq!(viewport.extent(), extent);
        let report = gpu_errors(&render.device, "validating resized HDR viewport", || {
            viewport.draw_with_diagnostics(frame, sample as u64)
        })??;
        assert_eq!(
            report.passes,
            ["Directional shadow", "HDR shade", "HDR resolve"]
        );
        assert_eq!(report.local_lights, Some(MAX_LOCAL_LIGHTS as u32));
    }
    println!("HDR viewport submitted all local lights after resize to 81 x 43");
    Ok(())
}
