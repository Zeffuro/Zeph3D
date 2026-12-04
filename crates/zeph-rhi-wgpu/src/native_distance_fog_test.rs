use anyhow::Result;
use zeph_rhi::{
    AntiAliasing, Extent, FogUniform, Frame, HeightFogUniform, LightingFrame, LightingUniforms,
    LightingVertex, Options,
};

use crate::{WgpuOffscreen, WgpuViewport, gpu_errors};

const SIZE: Extent = Extent {
    width: 65,
    height: 33,
};
const BLACK: [u8; 4] = [0, 0, 0, 255];

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_distance_fog_resolves_view_depth_in_linear_hdr() -> Result<()> {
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
        check_fog(&mut target)?;
    }
    Ok(())
}

fn check_fog(target: &mut WgpuOffscreen) -> Result<()> {
    let vertices = [
        [-1.0, -0.8],
        [1.0, -0.8],
        [1.0, 0.8],
        [-1.0, -0.8],
        [1.0, 0.8],
        [-1.0, 0.8],
    ]
    .map(|[x, y]| LightingVertex {
        position: [x, y, 0.5 + 0.3 * x],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.3, 0.5, 0.6, 0.0],
        roughness: 0.5,
        emission: 0.0,
    });
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let fog = FogUniform {
        view_depth: [0.0, 0.0, 1.0, 1.0],
        color_strength: [0.7, 0.1, 0.35, 1.0],
        distance: [1.4, 1.6, 0.0, 0.0],
    };
    let mut uniforms = LightingUniforms {
        camera_matrix: identity,
        light_matrix: identity,
        eye: [0.0, 0.0, 1.0, 1.0],
        sun: [0.0, 0.0, 1.0, 1.0],
        settings: [-1.0, 0.0, 3.0, 0.0],
        local_light_count: [0; 4],
        local_lights: Default::default(),
        fog: FogUniform::default(),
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
        clear: [0.05, 0.1, 0.2, 1.0],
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
    let unfogged = render(uniforms)?;
    uniforms.fog = FogUniform {
        color_strength: [0.7, 0.1, 0.35, 0.0],
        ..fog
    };
    assert_eq!(render(uniforms)?, unfogged);

    uniforms.fog = fog;
    let linear = render(uniforms)?;
    assert_eq!(pixel(&linear, 12, 16), pixel(&unfogged, 12, 16));
    assert_eq!(pixel(&linear, 32, 0), pixel(&unfogged, 32, 0));
    assert_ne!(pixel(&linear, 32, 0), BLACK);
    uniforms.settings[2] = 0.0;
    let lit = render(uniforms)?;
    for (x, factor) in [(32, 0.5), (52, 1.0)] {
        let unfogged = pixel(&unfogged, x, 16);
        let linear = pixel(&linear, x, 16);
        let lit = pixel(&lit, x, 16);
        for channel in 0..3 {
            let exposed = decode_srgb(unfogged[channel]) * (1.0 - factor)
                + 0.5 * fog.color_strength[channel] * factor;
            assert_channel(linear[channel], exposed);
            assert_channel(lit[channel], filmic(exposed));
        }
    }

    for mode in [1.0, 2.0, 4.0, 5.0] {
        uniforms.settings[2] = mode;
        uniforms.fog = FogUniform::default();
        let unfogged = render(uniforms)?;
        uniforms.fog = fog;
        assert_eq!(render(uniforms)?, unfogged, "view {mode}");
    }

    uniforms.settings[2] = 6.0;
    let factor = render(uniforms)?;
    uniforms.settings[0] = 8.0;
    assert_eq!(render(uniforms)?, factor);
    assert_eq!(pixel(&factor, 12, 16), BLACK);
    assert_eq!(pixel(&factor, 32, 0), BLACK);
    assert_eq!(pixel(&factor, 52, 16), [255; 4]);
    let middle = pixel(&factor, 32, 16);
    for channel in &middle[..3] {
        assert_channel(*channel, 0.5);
    }
    assert_eq!(pixel(&factor, 32, 7), middle);
    uniforms.fog.color_strength[3] = 0.5;
    let half_strength = render(uniforms)?;
    assert_channel(pixel(&half_strength, 32, 16)[0], 0.25);
    assert_channel(pixel(&half_strength, 52, 16)[0], 0.5);
    uniforms.fog = FogUniform::default();
    assert!(
        render(uniforms)?
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| *p == BLACK)
    );

    println!(
        "{} {} fog factor probes: near {:?}, midpoint {middle:?}, far {:?}, clear {:?}; linear midpoint {:?}",
        target.adapter_name(),
        target.anti_aliasing().as_str(),
        pixel(&factor, 12, 16),
        pixel(&factor, 52, 16),
        pixel(&factor, 32, 0),
        pixel(&linear, 32, 16),
    );
    uniforms.view_depth = [0.0, 0.0, -1.0, 1.0];
    uniforms.height_fog = HeightFogUniform {
        color_density: [0.2, 0.4, 0.6, 2.0],
        profile: [0.0, 16.0 / SIZE.height as f32, 0.0, 0.0],
    };
    check_height_fog(target, frame(uniforms), fog)?;
    uniforms.fog = fog;
    check_viewport(target, frame(uniforms))
}

fn check_height_fog(target: &mut WgpuOffscreen, frame: Frame<'_>, fog: FogUniform) -> Result<()> {
    let active = frame.lighting.unwrap();
    let mut render = |lighting| {
        target.draw_rgba8(Frame {
            lighting: Some(lighting),
            ..frame
        })
    };
    let mut lighting = active;
    lighting.uniforms.settings = [0.0, 0.0, 3.0, 0.0];
    lighting.uniforms.height_fog = HeightFogUniform::default();
    let without_fog = render(lighting)?;
    lighting.uniforms.height_fog = active.uniforms.height_fog;
    lighting.uniforms.height_fog.color_density[3] = 0.0;
    assert_eq!(render(lighting)?, without_fog);

    lighting.uniforms.height_fog = active.uniforms.height_fog;
    let linear = pixel(&render(lighting)?, 32, 16);
    let baseline = pixel(&without_fog, 32, 16);
    let base_transmission = (-1.0_f32).exp();
    for channel in 0..3 {
        assert_channel(
            linear[channel],
            decode_srgb(baseline[channel]) * base_transmission
                + lighting.uniforms.height_fog.color_density[channel] * (1.0 - base_transmission),
        );
    }

    let factor = render(active)?;
    assert_eq!(pixel(&factor, 32, 0), BLACK);
    // At x = 32 the parallel rays travel 0.5 units through constant-height fog.
    let probes = [24, 16, 8].map(|y| pixel(&factor, 32, y));
    for (rgba, density) in probes.into_iter().zip([2.0_f32, 2.0, 1.0]) {
        assert_eq!(rgba[3], 255);
        for &channel in &rgba[..3] {
            assert_channel(channel, 1.0 - (-0.5 * density).exp());
        }
    }

    lighting = active;
    lighting.uniforms.fog = fog;
    lighting.uniforms.fog.color_strength[3] = 0.5;
    let combined = render(lighting)?;
    assert_channel(pixel(&combined, 32, 16)[0], 1.0 - 0.75 * base_transmission);
    println!(
        "{} {} height fog probes: below, base and one half-height above {probes:?}",
        target.adapter_name(),
        target.anti_aliasing().as_str(),
    );
    Ok(())
}

fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
    let index = ((y * SIZE.width + x) * 4) as usize;
    bytes[index..index + 4].try_into().unwrap()
}

fn assert_channel(actual: u8, linear: f32) {
    let encoded = if linear <= 0.0031308 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    let expected = (encoded * 255.0).round() as u8;
    assert!(
        actual.abs_diff(expected) <= 2,
        "{actual} != {expected} for {linear}"
    );
}

fn decode_srgb(encoded: u8) -> f32 {
    let v = f32::from(encoded) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn filmic(color: f32) -> f32 {
    ((color * (2.51 * color + 0.03)) / (color * (2.43 * color + 0.59) + 0.14)).clamp(0.0, 1.0)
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
    for (sample, extent) in [SIZE, resized].into_iter().enumerate() {
        assert_eq!(viewport.resize(extent)?, extent != SIZE);
        assert_eq!(viewport.extent(), extent);
        let report = gpu_errors(&render.device, "validating resized fog viewport", || {
            viewport.draw_with_diagnostics(frame, sample as u64)
        })??;
        assert_eq!(
            report.passes,
            ["Directional shadow", "HDR shade", "HDR resolve"]
        );
        assert!(report.fog_active);
        assert!(report.height_fog_active);
    }
    frame.lighting.as_mut().unwrap().uniforms.fog = FogUniform::default();
    let report = viewport.draw_with_diagnostics(frame, 2)?;
    assert!(!report.fog_active);
    assert!(report.height_fog_active);
    frame.lighting.as_mut().unwrap().uniforms.settings[2] = 2.0;
    assert!(!viewport.draw_with_diagnostics(frame, 3)?.height_fog_active);
    let uniforms = &mut frame.lighting.as_mut().unwrap().uniforms;
    uniforms.settings[2] = 6.0;
    uniforms.height_fog.color_density[3] = 0.0;
    assert!(!viewport.draw_with_diagnostics(frame, 4)?.height_fog_active);
    println!("HDR viewport submitted fog and preserved all three passes after resize to 81 x 43");
    Ok(())
}
