use anyhow::Result;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, LightingFrame, LightingUniforms, LightingVertex, Options,
};

use crate::{WgpuOffscreen, WgpuViewport, gpu_errors};

const SIZE: Extent = Extent {
    width: 65,
    height: 33,
};
const BLACK: [u8; 4] = [0, 0, 0, 255];

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_bloom_filters_hdr_highlights_and_resizes() -> Result<()> {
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
        check_bloom(&mut target)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_perspective_ao_is_invariant_to_clip_scaling() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let extent = Extent {
        width: 161,
        height: 97,
    };
    let mut target = WgpuOffscreen::new_with_options(
        extent,
        Options {
            validation: true,
            ..Default::default()
        },
    )?;
    let quad = |left, right, half_height: f32, depth| {
        [
            [left, -half_height, depth],
            [right, -half_height, depth],
            [right, half_height, depth],
            [left, -half_height, depth],
            [right, half_height, depth],
            [left, half_height, depth],
        ]
        .map(|position| LightingVertex {
            position,
            normal: [0.0, 0.0, 1.0],
            ..Default::default()
        })
    };
    let vertices = [quad(-4.25, 4.25, 4.25, -4.0), quad(0.0, 0.65, 1.2, -3.6)].concat();
    let perspective: [[f32; 4]; 4] = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, -1.0],
        [0.0, 0.0, 0.1, 0.0],
    ];
    let frame = |scale| Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            vertices: &vertices,
            uniforms: LightingUniforms {
                camera_matrix: perspective.map(|column| column.map(|value| value * scale)),
                sun: [0.0, 0.0, 1.0, 0.0],
                ao: zeph_rhi::AoUniform {
                    settings: [0.7, 4.0, 0.0, 0.0],
                },
                settings: [0.0, 0.0, 9.0, 0.0],
                ..bytemuck::Zeroable::zeroed()
            },
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let base = target.draw_rgba8(frame(1.0))?;
    let scaled = target.draw_rgba8(frame(8.0))?;
    let contacts = base
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| (1..=245).contains(&pixel[0]))
        .count();
    let max_delta = base
        .iter()
        .zip(&scaled)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    println!(
        "{}: {contacts} contact pixels and {max_delta} peak channel difference",
        target.adapter_name()
    );
    assert!(contacts > 40, "missing AO contact pixels");
    assert!(max_delta <= 1, "homogeneous clip scaling changed AO");

    // A one-pixel strip on the left must not extend into off-screen AO taps.
    let edge_vertices = [quad(-4.25, 4.25, 4.25, -4.0), quad(-3.8, -3.75, 2.0, -3.8)].concat();
    let mut edge = frame(1.0);
    edge.lighting.as_mut().unwrap().vertices = &edge_vertices;
    let image = target.draw_rgba8(edge)?;
    let mut adjacent = (38..=58).map(|y| image[4 * (y * extent.width as usize + 1)]);
    assert!(adjacent.clone().any(|v| (1..=245).contains(&v)));
    assert!(adjacent.any(|v| v == 255), "AO repeated the border texel");
    Ok(())
}

fn check_bloom(target: &mut WgpuOffscreen) -> Result<()> {
    let quad = |left, right, emission| {
        [
            [left, -0.5],
            [right, -0.5],
            [right, 0.5],
            [left, -0.5],
            [right, 0.5],
            [left, 0.5],
        ]
        .map(|[x, y]| LightingVertex {
            position: [x, y, 0.5],
            normal: [0.0, 0.0, 1.0],
            albedo_metallic: [1.0, 1.0, 1.0, 0.0],
            roughness: 0.5,
            emission,
        })
    };
    let vertices = [quad(-0.65, -0.25, 4.0), quad(0.45, 0.85, 0.4)].concat();
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let mut uniforms = LightingUniforms {
        camera_matrix: identity,
        light_matrix: identity,
        eye: [0.0, 0.0, 1.0, 1.0],
        sun: [0.0, 0.0, 1.0, 0.0],
        settings: [-1.0, 0.0, 0.0, 0.0],
        local_light_count: [0; 4],
        local_lights: Default::default(),
        fog: Default::default(),
        bloom: [1.0, 0.0, 0.0, 0.0],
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
        clear: [0.0, 0.0, 0.0, 1.0],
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
    let off = target.draw_rgba8(frame(uniforms))?;
    assert_eq!(target.last_lighting_timings().unwrap()[3], 0.0);
    assert_eq!(pixel(&off, 28), BLACK);
    assert_ne!(pixel(&off, 52), BLACK);

    uniforms.bloom[1] = 1.0;
    let lit = target.draw_rgba8(frame(uniforms))?;
    assert_ne!(pixel(&lit, 28), BLACK);
    assert_eq!(pixel(&lit, 52), pixel(&off, 52));
    let elapsed = target.timed_frame(frame(uniforms))?;
    let times = target.last_lighting_timings().unwrap();
    assert!(times[3] > 0.0);
    assert_eq!(times[4], 0.0);
    assert_eq!(elapsed, times.iter().sum::<f64>());

    uniforms.bloom[0] = 8.0;
    assert_eq!(target.draw_rgba8(frame(uniforms))?, off);
    uniforms.bloom[0] = 1.0;
    uniforms.settings[2] = 7.0;
    let debug = target.draw_rgba8(frame(uniforms))?;
    assert_ne!(pixel(&debug, 18), BLACK);
    assert_ne!(pixel(&debug, 28), BLACK);
    assert_eq!(pixel(&debug, 52), BLACK);
    uniforms.bloom[1] = 0.0;
    assert!(
        target
            .draw_rgba8(frame(uniforms))?
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| *pixel == BLACK)
    );
    assert_eq!(target.last_lighting_timings().unwrap()[3], 0.0);
    uniforms.settings[2] = 1.0;
    let shadow = target.draw_rgba8(frame(uniforms))?;
    uniforms.bloom[1] = 1.0;
    assert_eq!(target.draw_rgba8(frame(uniforms))?, shadow);
    assert_eq!(target.last_lighting_timings().unwrap()[3], 0.0);

    uniforms.settings[2] = 3.0;
    let linear = target.draw_rgba8(frame(uniforms))?;
    assert_ne!(pixel(&linear, 28), BLACK);
    assert_ne!(pixel(&linear, 28), pixel(&lit, 28));
    println!(
        "{} {} bloom halo (lit/linear/debug) {:?}/{:?}/{:?}, bloom time {} ns",
        target.adapter_name(),
        target.anti_aliasing().as_str(),
        pixel(&lit, 28),
        pixel(&linear, 28),
        pixel(&debug, 28),
        times[3],
    );
    check_viewport(target, frame(uniforms))?;
    uniforms.settings[2] = 0.0;
    uniforms.ao.settings = [0.5, 1.0, 0.0, 0.0];
    uniforms.view_depth = [0.0, 0.0, -1.0, 1.0];
    for bloom in [0.0, 1.0, 0.0] {
        uniforms.bloom[1] = bloom;
        let ao_frame = frame(uniforms);
        let elapsed = target.timed_frame(ao_frame)?;
        let times = target.last_lighting_timings().unwrap();
        assert_eq!(times[3] > 0.0, bloom > 0.0);
        assert!(times[4] > 0.0);
        assert_eq!(elapsed, times.iter().sum::<f64>());
    }
    let flat = target.draw_rgba8(frame(uniforms))?;
    assert_eq!(pixel(&flat, 18), pixel(&off, 18));
    assert_eq!(pixel(&flat, 52), pixel(&off, 52));
    check_ao_viewport(target, frame(uniforms))?;
    uniforms.ao.settings[1] = 0.0;
    uniforms.bloom[1] = 1.0;
    assert_eq!(target.draw_rgba8(frame(uniforms))?, lit);
    let times = target.last_lighting_timings().unwrap();
    assert!(times[3] > 0.0);
    assert_eq!(times[4], 0.0);
    Ok(())
}

fn pixel(bytes: &[u8], x: u32) -> [u8; 4] {
    bytes.as_chunks::<4>().0[(SIZE.width * (SIZE.height / 2) + x) as usize]
}

fn check_viewport(target: &WgpuOffscreen, mut frame: Frame<'_>) -> Result<()> {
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
    let vertices = frame.lighting.unwrap().vertices.len();
    for (sample, extent) in [SIZE, resized].into_iter().enumerate() {
        assert_eq!(viewport.resize(extent)?, extent != SIZE);
        let report = gpu_errors(&render.device, "validating resized bloom viewport", || {
            viewport.draw_with_diagnostics(frame, sample as u64)
        })??;
        assert_eq!(
            report.passes,
            [
                "Directional shadow",
                "HDR shade",
                "HDR bloom",
                "HDR resolve"
            ]
        );
        assert!(report.bloom_active);
        assert_eq!(report.draw_calls, 4);
        assert_eq!(report.vertices, Some(2 * vertices + 6));
    }
    frame.lighting.as_mut().unwrap().uniforms.bloom[1] = 0.0;
    let report = viewport.draw_with_diagnostics(frame, 2)?;
    assert!(!report.bloom_active);
    assert_eq!(report.draw_calls, 3);
    assert_eq!(report.vertices, Some(2 * vertices + 3));
    Ok(())
}

fn check_ao_viewport(target: &WgpuOffscreen, mut frame: Frame<'_>) -> Result<()> {
    let render = &target.render;
    let mut viewport = WgpuViewport::new_with_anti_aliasing(
        &render.adapter,
        &render.device,
        &render.queue,
        SIZE,
        target.anti_aliasing(),
    )?;
    let report = gpu_errors(&render.device, "validating AO viewport", || {
        viewport.draw_with_diagnostics(frame, 0)
    })??;
    assert_eq!(
        report.passes,
        [
            "Directional shadow",
            "AO geometry",
            "HDR shade",
            "HDR resolve"
        ]
    );
    assert!(report.ao_active);
    assert!(!report.bloom_active);
    let vertices = frame.lighting.unwrap().vertices.len();
    assert_eq!(report.draw_calls, 4);
    assert_eq!(report.vertices, Some(3 * vertices + 3));

    assert!(viewport.resize(Extent {
        width: 81,
        height: 43,
    })?);
    frame.lighting.as_mut().unwrap().uniforms.bloom[1] = 1.0;
    let report = gpu_errors(&render.device, "validating resized AO viewport", || {
        viewport.draw_with_diagnostics(frame, 1)
    })??;
    assert_eq!(
        report.passes,
        [
            "Directional shadow",
            "AO geometry",
            "HDR shade",
            "HDR bloom",
            "HDR resolve",
        ]
    );
    assert!(report.ao_active);
    assert!(report.bloom_active);
    assert_eq!(report.draw_calls, 5);
    assert_eq!(report.vertices, Some(3 * vertices + 6));
    Ok(())
}
