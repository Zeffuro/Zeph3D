use zeph_rhi::{
    AoUniform, LocalLightUniform, LocalShadowUniform, MaterialUvVertex, ShadowCascadeUniform,
};

use super::*;

#[test]
#[ignore = "requires native Vulkan with timestamps, 4x MSAA and the validation layer on Windows"]
fn native_local_shadows_sample_spot_and_point_tiles_after_resize() -> Result<()> {
    let caster_quad = quad([0.1, 0.7], 0.75, [1.0; 4]);
    let lighting_vertex = |vertex: Vertex| LightingVertex {
        position: vertex.clip_position[..3].try_into().unwrap(),
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [1.0, 1.0, 1.0, 0.0],
        roughness: 0.6,
        emission: 0.0,
    };
    let receiver = quad([-0.95, 0.95], 0.25, [1.0; 4]).map(lighting_vertex);
    let opaque = [receiver, caster_quad.map(lighting_vertex)].concat();
    let cutout = caster_quad.map(|mut vertex| {
        vertex.normal_roughness = [0.0, 0.0, 1.0, 1.6];
        vertex.view_metallic = [0.0, AlphaMode::Mask.lighting_code(), 0.0, 0.0];
        vertex
    });
    let details = [MaterialDetailVertex {
        alpha_cutoff: 0.5,
        ..Default::default()
    }; 6];
    let uvs = [MaterialUvVertex::default(); 6];
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let mut shadow_matrix = identity;
    shadow_matrix[2][0] = -1.0;
    shadow_matrix[3][0] = 0.25;
    let make_uniforms = |spot, casts| {
        let mut lights = [LocalLightUniform::default(); zeph_rhi::MAX_LOCAL_LIGHTS];
        lights[0] = LocalLightUniform {
            position_range: [0.0, 0.0, 2.0, 4.0],
            color_intensity: [1.0, 1.0, 1.0, 12.0],
            direction_inner_cos: if spot {
                [0.0, 0.0, -1.0, 0.9]
            } else {
                [0.0; 4]
            },
            cone: [
                if spot { 0.7 } else { 0.0 },
                f32::from(spot),
                f32::from(casts),
                0.0,
            ],
        };
        let mut local_shadows = LocalShadowUniform::default();
        if casts {
            // The blocker moves left on the shadow map so the camera sees its entire shadow.
            let face = if spot { 0 } else { 5 };
            local_shadows.matrices[face] = shadow_matrix;
            local_shadows.counts[0] = face as u32 + 1;
        }
        LightingUniforms {
            camera_matrix: identity,
            light_matrix: identity,
            eye: [0.0, 0.0, 2.0, 0.0],
            sun: [0.0, 0.0, 1.0, 0.0],
            settings: [0.0, 0.0, 5.0, 0.0],
            local_light_count: [1, 0, 0, 0],
            local_lights: lights,
            fog: Default::default(),
            bloom: [0.0; 4],
            grade: Default::default(),
            ao: Default::default(),
            view_depth: [0.0, 0.0, -1.0, 2.0],
            height_fog: Default::default(),
            shadow_cascades: Default::default(),
            local_shadows,
            sky_matrix: Default::default(),
            environment_irradiance: Default::default(),
            grade_ranges: Default::default(),
            screen_edges: Default::default(),
        }
    };
    let extent = Extent {
        width: 120,
        height: 72,
    };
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
        let mask = target.upload_texture(TextureUpload {
            extent: Extent {
                width: 2,
                height: 1,
            },
            format: TextureFormat::Rgba8Srgb,
            mips: &[vec![255, 255, 255, 0, 255, 255, 255, 255]],
        })?;
        let neutral = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [128, 128, 255, 255])?;
        let draws = [Draw {
            first_vertex: 0,
            vertex_count: 6,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: mask,
                metallic_roughness: neutral,
                normal: neutral,
                occlusion: neutral,
                emissive: neutral,
                samplers: [TextureSampler::default(); 5],
                separate_uvs: true,
            }),
            alpha: AlphaMode::Mask,
        }];
        let frame = |spot, casts, textured| Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: if textured { &cutout } else { &[] },
            material_details: if textured { &details } else { &[] },
            material_uvs: if textured { &uvs } else { &[] },
            draws: if textured { &draws } else { &[] },
            lighting: Some(LightingFrame {
                radiance_3d: None,
                environment: None,
                material_decals: None,
                vertices: if textured { &receiver } else { &opaque },
                uniforms: make_uniforms(spot, casts),
            }),
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        for size in [
            target.extent,
            vk::Extent2D {
                width: 96,
                height: 64,
            },
        ] {
            if target.extent != size {
                resize_output(&mut target, size)?;
            }
            let probe = |pixels: &[u8], x| {
                pixels[((size.height / 4 * size.width + size.width * x / 100) * 4) as usize]
            };
            for (spot, textured) in [(true, false), (false, false), (false, true)] {
                let baseline = target.draw_rgba8(frame(spot, false, textured))?;
                assert_eq!(target.last_lighting_timings().unwrap()[3..], [0.0; 3]);
                let shadow = target.draw_rgba8(frame(spot, true, textured))?;
                let times = target.last_lighting_timings().unwrap();
                assert_eq!(times[3..5], [0.0; 2]);
                assert!(times[5].is_finite() && times[5] > 0.0, "{times:?}");
                let open = probe(&shadow, 18);
                let left = probe(&shadow, 38);
                let right = probe(&shadow, 52);
                assert_eq!(open, probe(&baseline, 18));
                assert!(probe(&baseline, 52).saturating_sub(right) > 40);
                if textured {
                    assert_eq!(left, probe(&baseline, 38));
                } else {
                    assert!(probe(&baseline, 38).saturating_sub(left) > 40);
                }
                assert_eq!(target.draw_rgba8(frame(spot, false, textured))?, baseline);
                assert_eq!(target.last_lighting_timings().unwrap()[5], 0.0);
                println!(
                    "{} Vulkan {anti_aliasing:?} {size:?} spot {spot} cutout {textured}: probes {open}/{left}/{right}",
                    target.adapter_name()
                );
            }
        }
        let mut combined = frame(false, true, true);
        let uniforms = &mut combined.lighting.as_mut().unwrap().uniforms;
        uniforms.settings[2] = 0.0;
        uniforms.ao = AoUniform {
            settings: [0.7, 1.0, 0.0, 0.0],
        };
        uniforms.shadow_cascades = ShadowCascadeUniform {
            far_matrix: identity,
            depth: [1.9, 2.1, 3.2, 4.0],
            bias: [0.001, 0.001, 0.0, 0.0],
        };
        target.timed_frame(combined)?;
        let times = target.last_lighting_timings().unwrap();
        assert_eq!(times[3], 0.0);
        assert!(times[4] > 0.0 && times[5] > 0.0, "{times:?}");
        combined.lighting.as_mut().unwrap().uniforms.bloom = [1.0, 1.0, 0.0, 0.0];
        target.timed_frame(combined)?;
        let times = target.last_lighting_timings().unwrap();
        assert!(
            times.iter().all(|time| time.is_finite() && *time > 0.0),
            "{times:?}"
        );
        let uniforms = &mut combined.lighting.as_mut().unwrap().uniforms;
        uniforms.settings[2] = 1.0;
        let directional = target.draw_rgba8(combined)?;
        assert_eq!(target.last_lighting_timings().unwrap()[5], 0.0);
        let uniforms = &mut combined.lighting.as_mut().unwrap().uniforms;
        uniforms.local_shadows = LocalShadowUniform::default();
        uniforms.local_lights[0].cone[2] = 0.0;
        assert_eq!(target.draw_rgba8(combined)?, directional);
    }
    Ok(())
}
