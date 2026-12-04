use anyhow::Result;
use zeph_rhi::{
    AntiAliasing, Extent, FogUniform, Frame, GradeUniform, LightingFrame, LightingUniforms,
    LightingVertex, Options,
};

use crate::{WgpuOffscreen, WgpuViewport, gpu_errors};

const SIZE: Extent = Extent {
    width: 65,
    height: 33,
};
const COLOR: [f32; 4] = [0.125, 0.5, 0.875, 1.0];
const GRADE: GradeUniform = GradeUniform {
    gain: [0.8, 1.2, 0.65, 1.0],
    contrast_saturation: [1.2, 0.65, 0.0, 0.0],
};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_color_grade_resolves_after_filmic_and_bypasses_debug_modes() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = WgpuOffscreen::new_with_options(
            SIZE,
            Options {
                anti_aliasing,
                validation: true,
                ..Default::default()
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        check_grade(&mut target)?;
    }
    Ok(())
}

fn check_grade(target: &mut WgpuOffscreen) -> Result<()> {
    let vertices =
        [[-0.8, -0.8, 0.5], [0.8, -0.8, 0.5], [0.0, 0.8, 0.5]].map(|position| LightingVertex {
            position,
            normal: [0.0, 0.0, 1.0],
            albedo_metallic: [1.0, 1.0, 1.0, 0.0],
            roughness: 0.5,
            emission: 4.0,
        });
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let mut uniforms = LightingUniforms {
        camera_matrix: identity,
        light_matrix: identity,
        eye: [0.0, 0.0, 1.0, 1.0],
        sun: [0.0, 0.0, 1.0, 0.0],
        settings: [-1.0, 0.0, 0.0, 0.0],
        local_light_count: [0; 4],
        local_lights: Default::default(),
        fog: FogUniform {
            view_depth: [0.0, 0.0, 1.0, 2.0],
            color_strength: COLOR,
            distance: [0.0, 1.0, 0.0, 0.0],
        },
        bloom: [0.6, 0.0, 0.0, 0.0],
        grade: GRADE,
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
        clear: COLOR,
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
    let graded = target.draw_rgba8(frame(uniforms))?;
    assert_reference(&graded, GRADE);
    uniforms.grade_ranges = [
        [-0.8, 0.0, -0.3, 0.03],
        [0.0, -0.5, 0.0, 0.08],
        [-0.4, -0.15, 0.0, 1.0],
    ];
    uniforms.grade.contrast_saturation[2..].copy_from_slice(&[0.4, -0.2]);
    let toned = target.draw_rgba8(frame(uniforms))?;
    assert_ne!(toned, graded);
    assert_balanced_reference(&toned, uniforms.grade, uniforms.grade_ranges);
    uniforms.settings[2] = 8.0;
    let bypass = target.draw_rgba8(frame(uniforms))?;
    uniforms.grade_ranges = Default::default();
    assert_eq!(bypass, target.draw_rgba8(frame(uniforms))?);
    uniforms.settings[2] = 0.0;
    let clipped_grade = GradeUniform {
        gain: [0.8, 0.65, 1.5, 1.0],
        contrast_saturation: [1.45, 1.5, 0.0, 0.0],
    };
    uniforms.grade = clipped_grade;
    let clipped = target.draw_rgba8(frame(uniforms))?;
    assert_reference(&clipped, clipped_grade);
    assert_eq!([clipped[0], clipped[2]], [0, 255]);

    uniforms.grade = GRADE;
    uniforms.grade.gain[3] = 0.0;
    let disabled = target.draw_rgba8(frame(uniforms))?;
    assert_reference(&disabled, uniforms.grade);
    assert_ne!(graded, disabled);
    uniforms.grade = GradeUniform::default();
    assert_eq!(target.draw_rgba8(frame(uniforms))?, disabled);
    uniforms.grade = GRADE;
    uniforms.settings[2] = 8.0;
    assert_eq!(target.draw_rgba8(frame(uniforms))?, disabled);
    uniforms.bloom[1] = 1.0;
    let ungraded_bloom = target.draw_rgba8(frame(uniforms))?;
    assert_ne!(ungraded_bloom, disabled);
    uniforms.settings[2] = 0.0;
    uniforms.grade.gain[3] = 0.0;
    assert_eq!(target.draw_rgba8(frame(uniforms))?, ungraded_bloom);
    uniforms.grade = GRADE;
    assert_ne!(target.draw_rgba8(frame(uniforms))?, ungraded_bloom);

    for mode in 1_u8..=7 {
        uniforms.settings[2] = f32::from(mode);
        let active = target.draw_rgba8(frame(uniforms))?;
        uniforms.grade.gain[3] = 0.0;
        assert_eq!(target.draw_rgba8(frame(uniforms))?, active, "mode {mode}");
        uniforms.grade = GRADE;
    }

    println!(
        "{} {} color grade {:?}, disabled {:?}, clipped {:?}",
        target.adapter_name(),
        target.anti_aliasing().as_str(),
        &graded[..4],
        &disabled[..4],
        &clipped[..4]
    );
    uniforms.settings[2] = 0.0;
    check_viewport(target, frame(uniforms))
}

fn assert_reference(image: &[u8], grade: GradeUniform) {
    assert_balanced_reference(image, grade, [[0.0; 4]; 3]);
}

fn assert_balanced_reference(image: &[u8], grade: GradeUniform, ranges: [[f32; 4]; 3]) {
    let mapped = std::array::from_fn(|channel| {
        let exposed = COLOR[channel] * 0.5;
        (exposed * (2.51 * exposed + 0.03) / (exposed * (2.43 * exposed + 0.59) + 0.14))
            .clamp(0.0, 1.0)
    });
    let [red, green, blue] = mapped;
    let y = red * 0.2126 + green * 0.7152 + blue * 0.0722;
    let expected: [u8; 3] = std::array::from_fn(|channel| {
        let value = mapped[channel];
        let linear = if grade.gain[3] == 1.0 {
            let [contrast, saturation, ..] = grade.contrast_saturation;
            let saturated = y + (value - y) * saturation;
            let mut value = (0.18 + (saturated - 0.18) * contrast) * grade.gain[channel];
            if ranges[2][3] > 0.0 {
                let smooth = |t: f32| {
                    let t = t.clamp(0.0, 1.0);
                    t * t * (3.0 - 2.0 * t)
                };
                let shadow = 1.0 - smooth(y.sqrt() * 2.0);
                let high = smooth(y.sqrt() * 2.0 - 1.0);
                let weights = [shadow, 1.0 - shadow - high, high];
                let warm = [0.25, 0.0, -0.25][channel] * grade.contrast_saturation[2];
                let tint = [0.125, -0.125, 0.125][channel] * grade.contrast_saturation[3];
                value *= 1.0 + warm + tint;
                value *= 1.0 + (0..3).map(|i| ranges[i][channel] * weights[i]).sum::<f32>();
                value = (value - ranges[0][3]) / (1.0 - ranges[0][3] - ranges[1][3]);
            }
            value.clamp(0.0, 1.0)
        } else {
            value
        };
        let srgb = if linear <= 0.0031308 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        (255.0 * srgb).round() as u8
    });
    let pixels = image.as_chunks::<4>().0;
    for pixel in [
        pixels[0],
        pixels[(SIZE.width * (SIZE.height / 2) + SIZE.width / 2) as usize],
    ] {
        assert!(
            pixel[..3]
                .iter()
                .zip(expected)
                .all(|(byte, expected)| byte.abs_diff(expected) <= 1),
            "pixel {pixel:?}, expected {expected:?}"
        );
        assert_eq!(pixel[3], 255);
    }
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
    for (sample, extent) in [
        SIZE,
        Extent {
            width: 81,
            height: 43,
        },
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(viewport.resize(extent)?, extent != SIZE);
        let report = gpu_errors(
            &render.device,
            "validating resized color grade viewport",
            || viewport.draw_with_diagnostics(frame, sample as u64),
        )??;
        assert!(report.grade_active && report.fog_active && report.bloom_active);
        assert_eq!(report.draw_calls, 4);
        assert_eq!(
            report.passes,
            [
                "Directional shadow",
                "HDR shade",
                "HDR bloom",
                "HDR resolve"
            ]
        );
    }
    frame.lighting.as_mut().unwrap().uniforms.settings[2] = 8.0;
    let report = viewport.draw_with_diagnostics(frame, 2)?;
    assert!(!report.grade_active);
    assert!(report.fog_active && report.bloom_active);
    assert_eq!(report.draw_calls, 4);
    Ok(())
}
