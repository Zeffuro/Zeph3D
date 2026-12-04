use super::*;

#[test]
#[ignore = "requires native Vulkan with timestamps, 4x MSAA and the validation layer on Windows"]
fn native_bloom_filters_hdr_and_skips_inactive_frames_after_reuse() -> Result<()> {
    let extent = Extent {
        width: 65,
        height: 33,
    };
    let vertices = quad([-0.2, 0.2], 0.7, [1.0; 4]).map(|vertex| LightingVertex {
        position: vertex.clip_position[..3].try_into().unwrap(),
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [1.0, 0.5, 0.25, 0.0],
        roughness: 0.5,
        emission: 8.0,
    });
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let frame = |view, threshold, intensity| Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            radiance_3d: None,
            environment: None,
            material_decals: None,
            vertices: &vertices,
            uniforms: LightingUniforms {
                camera_matrix: identity,
                light_matrix: identity,
                eye: [0.0, 0.0, 1.0, 1.0],
                sun: [0.0, 0.0, 1.0, 0.0],
                settings: [0.0, 0.0, view, 0.0],
                local_light_count: [0; 4],
                local_lights: Default::default(),
                fog: Default::default(),
                bloom: [threshold, intensity, 0.0, 0.0],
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
            },
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let probe = |pixels: &[u8], width, x, y| {
        let index = ((y * width + x) * 4) as usize;
        <[u8; 4]>::try_from(&pixels[index..index + 4]).unwrap()
    };
    let black = [0, 0, 0, 255];
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                gpu_timing: true,
                validation: cfg!(target_os = "windows"),
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let off = target.draw_rgba8(frame(0.0, 1.0, 0.0))?;
        assert_eq!(target.last_lighting_timings().unwrap()[3], 0.0);
        assert_eq!(probe(&off, extent.width, 40, 8), black);
        assert!(probe(&off, extent.width, 32, 8)[0] > 200);

        let on = target.draw_rgba8(frame(0.0, 1.0, 0.75))?;
        let pass_times = target.last_lighting_timings().unwrap();
        assert!(
            pass_times
                .iter()
                .all(|time| time.is_finite() && *time >= 0.0)
        );
        let halo = probe(&on, extent.width, 40, 8);
        assert!(halo[0] > halo[1] && halo[1] > 0);
        assert_eq!(probe(&on, extent.width, 2, 8), black);
        check_surface(&mut target, frame(0.0, 1.0, 0.75), &on)?;
        assert_eq!(target.draw_rgba8(frame(0.0, 100.0, 0.75))?, off);

        let isolated = target.draw_rgba8(frame(7.0, 1.0, 0.75))?;
        assert!(probe(&isolated, extent.width, 40, 8)[0] > 0);
        let disabled = target.draw_rgba8(frame(7.0, 1.0, 0.0))?;
        assert!(
            disabled
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == black)
        );
        let normals = target.draw_rgba8(frame(2.0, 1.0, 0.75))?;
        assert_eq!(normals, target.draw_rgba8(frame(2.0, 1.0, 0.0))?);
        assert_eq!(target.last_lighting_timings().unwrap()[3], 0.0);
        assert_eq!(target.draw_rgba8(frame(0.0, 1.0, 0.75))?, on);
        assert_eq!(target.draw_rgba8(frame(0.0, 1.0, 0.0))?, off);
        assert_eq!(target.last_lighting_timings().unwrap()[3], 0.0);

        let resized = vk::Extent2D {
            width: 81,
            height: 43,
        };
        resize_output(&mut target, resized)?;
        let resized_off = target.draw_rgba8(frame(0.0, 1.0, 0.0))?;
        assert_eq!(
            resized_off.len(),
            (resized.width * resized.height * 4) as usize
        );
        assert_eq!(probe(&resized_off, resized.width, 50, 10), black);
        let resized_on = target.draw_rgba8(frame(0.0, 1.0, 0.75))?;
        assert!(probe(&resized_on, resized.width, 50, 10)[0] > 0);
        check_surface(&mut target, frame(0.0, 1.0, 0.75), &resized_on)?;
        assert_eq!(target.draw_rgba8(frame(8.0, 1.0, 0.75))?, resized_on);
        assert_eq!(target.draw_rgba8(frame(0.0, 1.0, 0.0))?, resized_off);
        assert_eq!(target.last_lighting_timings().unwrap()[3], 0.0);
        let graded = check_grade(&mut target, frame(0.0, 1.0, 0.0))?;
        println!(
            "{} Vulkan bloom halo {halo:?}, pass timings {pass_times:?} ns, color grade {graded:?}",
            anti_aliasing.as_str()
        );
        let showcase = vk::Extent2D {
            width: 960,
            height: 600,
        };
        resize_output(&mut target, showcase)?;
        let on = target.draw_rgba8(frame(0.0, 1.0, 0.75))?;
        check_surface(&mut target, frame(0.0, 1.0, 0.75), &on)?;
    }
    Ok(())
}

fn check_surface(
    target: &mut VulkanOffscreen,
    mut frame: Frame<'_>,
    bloom_only: &[u8],
) -> Result<()> {
    let mut lighting = frame.lighting.unwrap();
    lighting.uniforms.ao.settings = [0.75, 1.0, 0.0, 0.0];
    frame.lighting = Some(lighting);
    assert_eq!(target.draw_rgba8(frame)?, bloom_only);
    let saved = |target: &VulkanOffscreen| {
        let lighting = target.resources.lighting.as_ref().unwrap();
        (
            lighting.ao_bloom_saved_bytes(),
            lighting.ao_depth_msaa_saved_bytes(),
        )
    };
    let shared_bytes = saved(target);
    println!(
        "{} Vulkan AO and bloom shared allocation saves {} bytes at {}x{}",
        target.anti_aliasing().as_str(),
        shared_bytes.0,
        target.extent.width,
        target.extent.height
    );
    if target.anti_aliasing() == AntiAliasing::Msaa4x {
        println!(
            "Vulkan AO depth and multisampled HDR shared allocation saves {} bytes at {}x{}",
            shared_bytes.1, target.extent.width, target.extent.height
        );
    } else {
        assert_eq!(shared_bytes.1, 0);
    }
    let times = target.last_lighting_timings().unwrap();
    assert!(times[3] > 0.0 && times[4] > 0.0);
    assert_eq!(target.draw_rgba8(frame)?, bloom_only);

    lighting.uniforms.settings[2] = 9.0;
    frame.lighting = Some(lighting);
    let factor = target.draw_rgba8(frame)?;
    let times = target.last_lighting_timings().unwrap();
    assert_eq!(times[3], 0.0);
    assert!(times[4] > 0.0);
    assert_eq!(&factor[..4], &[0, 0, 0, 255]);
    let center =
        ((target.extent.height / 4 * target.extent.width + target.extent.width / 2) * 4) as usize;
    assert_eq!(&factor[center..center + 4], &[255; 4]);
    assert_eq!(target.draw_rgba8(frame)?, factor);

    let active = frame;
    lighting.uniforms.settings[2] = 0.0;
    lighting.uniforms.ao.settings[1] = 0.0;
    frame.lighting = Some(lighting);
    assert_eq!(target.draw_rgba8(frame)?, bloom_only);
    assert_eq!(target.last_lighting_timings().unwrap()[4], 0.0);
    assert_eq!(target.draw_rgba8(active)?, factor);
    assert_eq!(saved(target), shared_bytes);
    Ok(())
}

fn check_grade(target: &mut VulkanOffscreen, mut frame: Frame<'_>) -> Result<[u8; 4]> {
    frame.clear = [0.125, 0.5, 0.875, 1.0];
    let mut lighting = frame.lighting.unwrap();
    lighting.uniforms.settings[0] = -1.0;
    frame.lighting = Some(lighting);
    let disabled = target.draw_rgba8(frame)?;
    assert!(matches!(
        &disabled[..4],
        [70..=72, 164..=166, 198..=200, 255]
    ));

    lighting.uniforms.grade = zeph_rhi::GradeUniform {
        gain: [0.8, 1.2, 0.65, 1.0],
        contrast_saturation: [1.2, 0.65, 0.0, 0.0],
    };
    frame.lighting = Some(lighting);
    let graded = target.draw_rgba8(frame)?;
    assert!(matches!(&graded[..4], [96..=98, 181..=183, 160..=162, 255]));

    lighting.uniforms.settings[2] = 8.0;
    frame.lighting = Some(lighting);
    assert_eq!(target.draw_rgba8(frame)?, disabled);
    assert_eq!(target.last_lighting_timings().unwrap()[3], 0.0);
    Ok(graded[..4].try_into().unwrap())
}
