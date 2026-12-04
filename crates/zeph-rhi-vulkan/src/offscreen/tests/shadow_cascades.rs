use zeph_rhi::ShadowCascadeUniform;

use super::*;

#[test]
#[ignore = "requires native Vulkan with timestamps, 4x MSAA and the validation layer on Windows"]
fn native_shadow_cascades_render_both_tiles_across_resize_and_reuse() -> Result<()> {
    let vertices = [
        quad([-0.95, 0.95], 0.3, [1.0; 4]),
        quad([-0.15, 0.15], 0.7, [1.0; 4]),
    ]
    .concat()
    .into_iter()
    .map(|vertex| LightingVertex {
        position: vertex.clip_position[..3].try_into().unwrap(),
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [1.0, 1.0, 1.0, 0.0],
        roughness: 0.7,
        emission: 0.0,
    })
    .collect::<Vec<_>>();
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let mut near = identity;
    near[2][0] = 1.0;
    let mut far = identity;
    far[2][0] = -1.0;
    let cascades = ShadowCascadeUniform {
        far_matrix: far,
        depth: [1.9, 2.1, 3.2, 4.0],
        bias: [0.001, 0.001, 0.0, 0.0],
    };
    let frame = |view, active| Frame {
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
                light_matrix: near,
                eye: [0.0, 0.0, 1.0, 1.0],
                sun: [0.0, 0.0, 1.0, 8.0],
                settings: [0.0, 0.0, view, 0.0],
                local_light_count: [0; 4],
                local_lights: Default::default(),
                fog: Default::default(),
                bloom: [0.0; 4],
                grade: Default::default(),
                ao: Default::default(),
                view_depth: [-1.0, 0.0, 0.0, 2.0],
                height_fog: Default::default(),
                shadow_cascades: if active { cascades } else { Default::default() },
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

    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            Extent {
                width: 100,
                height: 50,
            },
            Options {
                anti_aliasing,
                gpu_timing: true,
                validation: cfg!(target_os = "windows"),
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        for extent in [
            target.extent,
            vk::Extent2D {
                width: 84,
                height: 56,
            },
        ] {
            if target.extent != extent {
                resize_output(&mut target, extent)?;
            }
            let probe = |pixels: &[u8], x| {
                let i = (((extent.height / 4) * extent.width + x) * 4) as usize;
                pixels[i]
            };
            let baseline_depth = target.draw_rgba8(frame(1.0, false))?;
            let baseline_lit = target.draw_rgba8(frame(0.0, false))?;
            let atlas = target.draw_rgba8(frame(1.0, true))?;
            let tiles = [
                probe(&atlas, extent.width * 17 / 40),
                probe(&atlas, extent.width * 23 / 40),
            ];
            let receiver = probe(&atlas, extent.width / 4);
            assert!(
                tiles
                    .iter()
                    .all(|depth| depth.saturating_sub(receiver) > 20)
            );
            let shaded = target.draw_rgba8(frame(0.0, true))?;
            let left = extent.width * 3 / 10;
            let right = extent.width * 7 / 10;
            let far_shadow = probe(&shaded, left);
            let near_shadow = probe(&shaded, right);
            assert!(probe(&baseline_lit, left).saturating_sub(far_shadow) > 20);
            assert!(probe(&baseline_lit, right).abs_diff(near_shadow) <= 1);
            assert_eq!(target.draw_rgba8(frame(1.0, false))?, baseline_depth);
            assert_eq!(target.draw_rgba8(frame(0.0, false))?, baseline_lit);
            assert_eq!(target.draw_rgba8(frame(1.0, true))?, atlas);
            assert_eq!(target.draw_rgba8(frame(0.0, true))?, shaded);
            let times = target.last_lighting_timings().unwrap();
            assert!(
                times[..3]
                    .iter()
                    .all(|time| time.is_finite() && *time >= 0.0)
            );
            assert_eq!(times[3..], [0.0; 3]);
            println!(
                "{} Vulkan {:?} {extent:?} tile depths {tiles:?}, shaded near {near_shadow}, far {far_shadow}",
                target.adapter_name(),
                anti_aliasing
            );
        }
    }
    Ok(())
}
