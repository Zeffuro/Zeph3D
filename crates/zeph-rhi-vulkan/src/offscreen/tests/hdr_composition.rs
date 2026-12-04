use zeph_rhi::{AoUniform, FogUniform, GradeUniform, MaterialUvVertex};

use super::*;

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_hdr_world_sprite_cutout_preserves_depth_and_atlas_mip() -> Result<()> {
    let extent = Extent {
        width: 96,
        height: 48,
    };
    let cel = [[255, 0, 0, 127], [255, 0, 0, 128], [0, 0, 255, 255]];
    let neighbor = [255, 0, 255, 255];
    let texels = [cel[0], cel[1], cel[2], neighbor];
    let mut mips = vec![(0..64 * 64).flat_map(|i| texels[(i % 64) / 16]).collect()];
    mips.extend((0..6).rev().map(|level| neighbor.repeat(1 << (2 * level))));
    let sprite = |z, u_scale| {
        quad([-0.5, -0.25], z, [1.0; 4]).map(|mut vertex| {
            vertex.uv = [vertex.uv[0] * u_scale, 0.5];
            vertex
        })
    };
    let mut uniforms: LightingUniforms = bytemuck::Zeroable::zeroed();
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    uniforms.camera_matrix = identity;
    uniforms.light_matrix = identity;
    uniforms.sun[2] = 1.0;
    uniforms.view_depth = [0.0, 0.0, -1.0, 2.0];
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                validation: cfg!(target_os = "windows"),
                ..Options::default()
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        println!(
            "{} effective {}",
            target.adapter_name(),
            anti_aliasing.as_str()
        );
        let full = target.upload_texture(TextureUpload {
            extent: Extent {
                width: 3,
                height: 1,
            },
            format: TextureFormat::Rgba8Unorm,
            mips: &[cel.as_flattened().to_vec()],
        })?;
        let atlas = target.upload_texture(TextureUpload {
            extent: Extent {
                width: 64,
                height: 64,
            },
            format: TextureFormat::Rgba8Unorm,
            mips: &mips,
        })?;
        let rear = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [0, 255, 0, 255])?;
        let tone = 232;
        let cutout = [[0, tone, 0, 255], [tone, 0, 0, 255], [0, 0, tone, 255]];
        for (texture, u_scale, expected) in [
            (DrawTexture::WorldCutoutSprite(full), 1.0, cutout),
            (DrawTexture::WorldAtlasSprite(atlas), 0.75, cutout),
            (
                DrawTexture::WorldCutoutSprite(atlas),
                0.75,
                [[tone, 0, tone, 255]; 3],
            ),
        ] {
            let vertices = [sprite(0.75, u_scale), sprite(0.5, 1.0)].concat();
            let draws = [(0, texture), (6, DrawTexture::WorldSprite(rear))].map(
                |(first_vertex, texture)| Draw {
                    first_vertex,
                    vertex_count: 6,
                    texture: Some(texture),
                    alpha: AlphaMode::Opaque,
                },
            );
            let pixels = target.draw_rgba8(Frame {
                clear: [0.0, 0.0, 0.0, 1.0],
                vertices: &vertices,
                material_details: &[],
                material_uvs: &[],
                draws: &draws,
                lighting: Some(LightingFrame {
                    vertices: &[],
                    uniforms,
                    environment: None,
                    material_decals: None,
                    radiance_3d: None,
                }),
                project_surfaces: &[],
                terrain: None,
                radiance_2d: None,
                visibility: None,
            })?;
            let actual = [25, 29, 33].map(|x| pixels.as_chunks::<4>().0[12 * 96 + x]);
            assert_eq!(actual, expected, "{texture:?}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_hdr_composition_preserves_depth_order_and_overlay_pixels() -> Result<()> {
    let extent = Extent {
        width: 96,
        height: 48,
    };
    let mut guide_vertices = quad([-0.95, 0.95], 0.55, [0.0, 0.5, 0.0, 1.0]);
    guide_vertices.reverse();
    for vertex in &mut guide_vertices {
        vertex.clip_position = vertex.clip_position.map(|component| component * 2.0);
    }
    let vertices = [
        material_quad([-0.85, -0.35], 0.8, AlphaMode::Opaque),
        material_quad([-0.25, 0.25], 0.4, AlphaMode::Blend),
        particle_quad([-0.95, 0.95], 0.6, [1.0, 0.0, 0.0, 0.5], 10.0),
        particle_quad([0.45, 0.95], 0.5, [0.0, 1.0, 0.0, 0.5], 0.5),
        overlay_quad([-1.0, 1.0], 0.8, [0.25, 0.0, 0.0, 1.0]),
        overlay_quad([-1.0, 1.0], 0.5, [0.0, 0.25, 0.0, 1.0]),
        overlay_quad([0.5, 1.0], 0.2, [0.0, 0.0, 0.25, 1.0]),
        guide_vertices,
    ]
    .concat();
    let details = [MaterialDetailVertex {
        tangent: [1.0, 0.0, 0.0, 1.0],
        emissive_occlusion: [1.0; 4],
        normal_scale: 1.0,
        alpha_cutoff: 0.5,
    }; 12];
    let uvs = [MaterialUvVertex::default(); 12];
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let uniforms = LightingUniforms {
        camera_matrix: identity,
        light_matrix: identity,
        eye: [0.0, 0.0, 1.0, 1.0],
        sun: [0.0, 0.0, 1.0, 0.0],
        settings: [0.0; 4],
        local_light_count: [0; 4],
        local_lights: Default::default(),
        fog: Default::default(),
        bloom: [0.0; 4],
        grade: Default::default(),
        ao: Default::default(),
        view_depth: [0.0, 0.0, -1.0, 2.0],
        height_fog: Default::default(),
        shadow_cascades: Default::default(),
        local_shadows: Default::default(),
        sky_matrix: Default::default(),
        environment_irradiance: Default::default(),
        grade_ranges: Default::default(),
        screen_edges: Default::default(),
    };
    let probe = |pixels: &[u8], x, y| {
        let index = ((y * extent.width + x) * 4) as usize;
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
        println!("HDR composition on {}", target.adapter_name());
        let white = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [255; 4])?;
        let normal = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [128, 128, 255, 255])?;
        let black_texel = upload_texel(&mut target, TextureFormat::Rgba8Srgb, black)?;
        let blue = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [0, 0, 255, 255])?;
        let glyph = target.upload_texture(TextureUpload {
            extent: Extent {
                width: 2,
                height: 1,
            },
            format: TextureFormat::Rgba8Srgb,
            mips: &[vec![255, 255, 255, 0, 255, 255, 255, 255]],
        })?;
        let material = |emissive| {
            Some(DrawTexture::DetailedMaterial {
                base_color: white,
                metallic_roughness: white,
                normal,
                occlusion: black_texel,
                emissive,
                samplers: [TextureSampler::default(); 5],
                separate_uvs: true,
            })
        };
        let draw = |first_vertex, alpha, texture| Draw {
            first_vertex,
            vertex_count: 6,
            texture,
            alpha,
        };
        let opaque = draw(0, AlphaMode::Opaque, material(black_texel));
        let red = draw(12, AlphaMode::Blend, None);
        let translucent = draw(6, AlphaMode::Blend, material(blue));
        let green = draw(18, AlphaMode::Blend, None);
        let overlays = [
            draw(24, AlphaMode::Opaque, None),
            draw(30, AlphaMode::Opaque, Some(DrawTexture::Sprite(glyph))),
            draw(36, AlphaMode::Opaque, None),
        ];
        let draws = [
            opaque,
            red,
            translucent,
            green,
            overlays[0],
            overlays[1],
            overlays[2],
        ];
        let frame = |draws, uniforms| Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices[..42],
            draws,
            material_details: &details,
            material_uvs: &uvs,
            lighting: Some(LightingFrame {
                radiance_3d: None,
                environment: None,
                material_decals: None,
                vertices: &[],
                uniforms,
            }),
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        let original = frame(&draws, uniforms);
        let overlay_probes = |pixels: &[u8]| [24, 60, 84].map(|x| probe(pixels, x, 36));
        let overlay_colors = [[137, 0, 0, 255], [0, 137, 0, 255], [0, 0, 137, 255]];
        let non_material_draws =
            [red, green, overlays[0], overlays[1], overlays[2]].map(|mut draw| {
                draw.first_vertex -= 12;
                draw
            });
        let non_material = Frame {
            vertices: &vertices[12..42],
            material_details: &[],
            material_uvs: &[],
            draws: &non_material_draws,
            ..original
        };
        let non_material_pixels = target.draw_rgba8(non_material)?;
        assert_eq!(overlay_probes(&non_material_pixels), overlay_colors);
        assert!(probe(&non_material_pixels, 18, 12)[0] > 0);

        let pixels = target.draw_rgba8(original)?;
        let under_blue = probe(&pixels, 48, 12);
        assert!(
            under_blue[2] > under_blue[0] && under_blue[0] > 0,
            "{under_blue:?}"
        );
        assert_eq!(probe(&pixels, 18, 12), black);
        assert!(probe(&pixels, 80, 12)[1] > 0);
        assert_eq!(overlay_probes(&pixels), overlay_colors);

        let mut reversed = draws;
        reversed.swap(1, 2);
        let reversed = target.draw_rgba8(frame(&reversed, uniforms))?;
        let above_blue = probe(&reversed, 48, 12);
        assert!(
            above_blue[0] > above_blue[2] && above_blue[2] > 0,
            "{above_blue:?}"
        );

        let mut effects = uniforms;
        effects.fog = FogUniform {
            view_depth: [0.0, 0.0, 1.0, 0.0],
            color_strength: [0.0, 1.0, 1.0, 1.0],
            distance: [1.0, 2.0, 0.0, 0.0],
        };
        let fogged = probe(&target.draw_rgba8(frame(&draws, effects))?, 34, 12);
        assert!(
            fogged[0] == 0 && fogged[1] > 0 && fogged[2] > 0,
            "{fogged:?}"
        );
        effects.settings[0] = -2.0;
        effects.bloom = [0.1, 0.75, 0.0, 0.0];
        effects.ao = AoUniform {
            settings: [0.75, 1.0, 0.0, 0.0],
        };
        effects.grade = GradeUniform {
            gain: [0.0, 2.0, 1.0, 1.0],
            contrast_saturation: [1.0, 1.0, 0.0, 0.0],
        };
        let effected = target.draw_rgba8(frame(&draws, effects))?;
        assert_eq!(overlay_probes(&effected), overlay_probes(&pixels));
        let timings = target.last_lighting_timings().unwrap();
        assert!(timings[3] > 0.0 && timings[4] > 0.0);

        let world_only = [opaque, translucent];
        for view in [1.0, 9.0, 10.0] {
            let mut debug = uniforms;
            debug.settings[2] = view;
            debug.ao = AoUniform {
                settings: [0.75, 1.0, 0.0, 0.0],
            };
            let without_composition = Frame {
                vertices: &vertices[..12],
                ..frame(&world_only, debug)
            };
            assert_eq!(
                target.draw_rgba8(frame(&draws, debug))?,
                target.draw_rgba8(without_composition)?,
                "debug view {view}"
            );
        }
        for view in [3.0, 7.0, 8.0] {
            let mut debug = uniforms;
            debug.settings[2] = view;
            debug.bloom = [0.1, 0.75, 0.0, 0.0];
            let isolated = target.draw_rgba8(frame(&draws, debug))?;
            assert!(probe(&isolated, 34, 12)[0] > 0, "debug view {view}");
            if view == 8.0 {
                assert_eq!(overlay_probes(&isolated), overlay_probes(&pixels));
            } else {
                assert_eq!(probe(&isolated, 60, 42), black);
            }
        }

        let guide = draw(42, AlphaMode::Opaque, Some(DrawTexture::WorldGuide));
        let with_guide_draws = [
            opaque,
            guide,
            red,
            translucent,
            green,
            overlays[0],
            overlays[1],
            overlays[2],
        ];
        let with_guide = |uniforms| Frame {
            vertices: &vertices,
            ..frame(&with_guide_draws, uniforms)
        };
        let guide_draws = [Draw {
            first_vertex: 0,
            ..guide
        }];
        let guide_only = |uniforms| Frame {
            vertices: &guide_vertices,
            draws: &guide_draws,
            material_details: &[],
            material_uvs: &[],
            ..frame(&draws, uniforms)
        };
        let guided = target.draw_rgba8(with_guide(uniforms))?;
        let solid = target.draw_rgba8(guide_only(uniforms))?;
        let guide_pixel = probe(&solid, 80, 12);
        assert!(guide_pixel[1] > 0);
        assert!(probe(&pixels, 82, 3)[1] > 0);
        assert_eq!(probe(&guided, 82, 3), guide_pixel);
        assert_eq!(probe(&guided, 18, 12), black);
        let in_front = probe(&guided, 48, 12);
        assert!(in_front[0] > 0 && in_front[1] > 0 && in_front[2] == 0);
        assert_eq!(overlay_probes(&guided), overlay_colors);

        let mut exposure = uniforms;
        exposure.settings[0] = -2.0;
        let dimmed = target.draw_rgba8(guide_only(exposure))?;
        assert!(probe(&dimmed, 80, 12)[1] < guide_pixel[1]);
        let mut grade = uniforms;
        grade.grade = GradeUniform {
            gain: [1.0, 0.0, 1.0, 1.0],
            contrast_saturation: [1.0, 1.0, 0.0, 0.0],
        };
        let graded = target.draw_rgba8(guide_only(grade))?;
        assert_eq!(probe(&graded, 80, 12), black);
        for view in [3.0, 7.0, 8.0] {
            let mut debug = grade;
            debug.settings[2] = view;
            debug.bloom = [0.1, 0.75, 0.0, 0.0];
            let visible = target.draw_rgba8(guide_only(debug))?;
            assert!(probe(&visible, 80, 12)[1] > 0, "debug view {view}");
        }
        for view in [1.0, 2.0, 4.0, 5.0, 6.0, 9.0, 10.0, 11.0] {
            let mut debug = effects;
            debug.settings[2] = view;
            assert_eq!(
                target.draw_rgba8(with_guide(debug))?,
                target.draw_rgba8(frame(&draws, debug))?,
                "debug view {view}"
            );
        }

        resize_output(
            &mut target,
            vk::Extent2D {
                width: 97,
                height: 49,
            },
        )?;
        assert_eq!(target.draw_rgba8(non_material)?.len(), 97 * 49 * 4);
        resize_output(
            &mut target,
            vk::Extent2D {
                width: extent.width,
                height: extent.height,
            },
        )?;
        assert_eq!(target.draw_rgba8(original)?, pixels);
        assert_eq!(target.draw_rgba8(with_guide(uniforms))?, guided);
        target.unload_texture(glyph)?;
        assert!(
            target
                .draw_rgba8(original)
                .unwrap_err()
                .to_string()
                .contains("invalid Vulkan texture handle")
        );
        assert!(
            target
                .timed_frame(Frame {
                    vertices: &vertices[..12],
                    draws: &world_only,
                    ..original
                })?
                .is_finite()
        );
        println!(
            "{anti_aliasing:?} Vulkan HDR order {under_blue:?} / {above_blue:?}, fog {fogged:?}"
        );
    }
    Ok(())
}

fn material_quad(x: [f32; 2], depth: f32, alpha: AlphaMode) -> [Vertex; 6] {
    let opacity = if alpha == AlphaMode::Blend { 0.5 } else { 1.0 };
    quad(x, depth, [1.0, 1.0, 1.0, opacity]).map(|mut vertex| {
        vertex.normal_roughness = [0.0, 0.0, 1.0, 1.5];
        vertex.view_metallic = [1.0, alpha.lighting_code(), 0.0, 0.0];
        vertex
    })
}

fn particle_quad(x: [f32; 2], depth: f32, color: [f32; 4], world_depth: f32) -> [Vertex; 6] {
    quad(x, depth, color).map(|mut vertex| {
        vertex.normal_roughness = [0.0, 0.0, world_depth, 0.0];
        vertex
    })
}

fn overlay_quad(x: [f32; 2], depth: f32, color: [f32; 4]) -> [Vertex; 6] {
    quad(x, depth, color).map(|mut vertex| {
        vertex.clip_position[1] -= 1.0;
        vertex
    })
}
