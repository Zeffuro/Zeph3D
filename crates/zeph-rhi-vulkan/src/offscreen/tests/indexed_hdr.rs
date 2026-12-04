use zeph_rhi::{
    AoUniform, LocalLightUniform, LocalShadowUniform, LocalShadowUpdate,
    ResidentVisibilityInstances, ShadowCascadeUniform, VisibilityFrame, VisibilityInstance,
    VisibilityMaterialVertex, VisibilityMesh, VisibilityView,
};

use super::*;

#[test]
#[ignore = "requires native Vulkan with timestamps, 4x MSAA and the validation layer on Windows"]
fn native_indexed_hdr_preserves_cutouts_and_casts_outside_the_camera() -> Result<()> {
    let panel = |bottom, top| {
        [[-1.0, bottom], [1.0, bottom], [1.0, top], [-1.0, top]].map(|[x, y]| {
            VisibilityMaterialVertex {
                position: [x, y, 0.0],
                color: [1.0; 4],
                uv: [x * 0.5 + 0.5, 0.5],
                normal_roughness: [0.0, 0.0, 1.0, 1.6],
                surface: [0.0, 0.0, 0.5, 0.0],
                ..Default::default()
            }
        })
    };
    let mesh = VisibilityMesh::new_textured(
        [panel(-0.75, 1.0), panel(-1.0, -0.75)].concat(),
        vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
    )?;
    let grouped = VisibilityMesh::new_authored(
        [panel(-0.75, 1.0), panel(-1.0, -0.75)].concat(),
        vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
        vec![vec![6, 6]],
    )?;
    let receiver = VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.25, 0.95],
        color: [1.0; 4],
    };
    let caster = VisibilityInstance {
        center_half_size: [1.35, 0.0, 0.75, 0.23],
        color: [1.0; 4],
    };
    let excluded = VisibilityInstance {
        center_half_size: [8.0, 0.0, 0.75, 0.23],
        color: [1.0; 4],
    };
    let only_receiver = ResidentVisibilityInstances::new(vec![receiver])?;
    let both = ResidentVisibilityInstances::new(vec![receiver, caster])?;
    let with_excluded = ResidentVisibilityInstances::new(vec![receiver, caster, excluded])?;
    let grown = ResidentVisibilityInstances::new(vec![receiver, caster, excluded, caster, caster])?;
    let empty = ResidentVisibilityInstances::new(Vec::new())?;
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let eye = [0.0, 0.0, 2.0, 0.0];
    let view = VisibilityView::with_eye(identity, eye)?;
    assert!(view.contains(&receiver));
    assert!(!view.contains(&caster));

    let mut shear = identity;
    shear[2][0] = -1.8;
    shear[3][0] = 0.45;
    let uniforms = LightingUniforms {
        camera_matrix: identity,
        light_matrix: shear,
        eye,
        sun: [0.0, 0.0, 1.0, 8.0],
        settings: [0.0, 0.0, 11.0, 0.0],
        local_light_count: [0; 4],
        local_lights: Default::default(),
        fog: Default::default(),
        bloom: [0.0; 4],
        grade: Default::default(),
        ao: Default::default(),
        view_depth: [0.0, 0.0, -1.0, 1.5],
        height_fog: Default::default(),
        shadow_cascades: ShadowCascadeUniform {
            far_matrix: shear,
            depth: [1.9, 2.1, 3.2, 4.0],
            bias: [0.001, 0.001, 0.0, 0.0],
        },
        local_shadows: Default::default(),
        sky_matrix: Default::default(),
        environment_irradiance: Default::default(),
        grade_ranges: Default::default(),
        screen_edges: Default::default(),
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
        let material = Some(DrawTexture::DetailedMaterial {
            base_color: mask,
            metallic_roughness: neutral,
            normal: neutral,
            occlusion: neutral,
            emissive: neutral,
            samplers: [TextureSampler::default(); 5],
            separate_uvs: true,
        });
        let masked = [
            Draw {
                first_vertex: 0,
                vertex_count: 6,
                texture: material,
                alpha: AlphaMode::Mask,
            },
            Draw {
                first_vertex: 6,
                vertex_count: 6,
                texture: material,
                alpha: AlphaMode::Opaque,
            },
        ];
        let opaque = [
            Draw {
                alpha: AlphaMode::Opaque,
                ..masked[0]
            },
            masked[1],
        ];
        let frame = |active, draws, uniforms| Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws,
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
            visibility: Some(VisibilityFrame::with_mesh(view, &mesh, active)),
        };
        let flat_quad = |x, y: f32, depth| {
            quad(x, depth, [1.0; 4]).map(|vertex| LightingVertex {
                position: [
                    vertex.clip_position[0],
                    vertex.clip_position[1] * (2.0 * y) - y,
                    depth,
                ],
                normal: [1.0, 0.0, 0.0],
                albedo_metallic: [1.0, 1.0, 1.0, 0.0],
                roughness: 0.6,
                emission: 0.0,
            })
        };
        let flat_caster = flat_quad([1.12, 1.58], 0.23, 0.75);
        let sample = |pixels: &[u8], x, y| {
            let i = ((y * extent.width + x) * 4) as usize;
            <[u8; 4]>::try_from(&pixels[i..i + 4]).unwrap()
        };
        let sites = |pixels: &[u8]| [79, 94].map(|x| sample(pixels, x, 36)[1]);
        let binding =
            |target: &VulkanOffscreen, tile| target.resources.commands.indexed_shadow_binding(tile);
        let local_update = |target: &VulkanOffscreen| {
            target
                .resources
                .lighting
                .as_ref()
                .unwrap()
                .local_shadow_update()
        };
        let mut far = uniforms;
        far.view_depth[3] = 3.0;
        far.light_matrix = identity;
        let local = |spot| {
            let mut local = uniforms;
            local.settings[2] = 12.0;
            local.local_light_count[0] = 1;
            local.local_lights[0] = LocalLightUniform {
                position_range: [0.0, 0.0, 3.0, 5.0],
                color_intensity: [1.0; 4],
                direction_inner_cos: if spot {
                    [0.0, 0.0, -1.0, 0.9]
                } else {
                    [0.0; 4]
                },
                cone: if spot {
                    [0.7, 1.0, 1.0, 0.0]
                } else {
                    [0.0, 0.0, 1.0, 0.0]
                },
            };
            let face = if spot { 0 } else { 5 };
            local.local_shadows = LocalShadowUniform::default();
            local.local_shadows.matrices[face] = shear;
            local.local_shadows.counts[0] = face as u32 + 1;
            local
        };
        for (case, tile, mode) in [
            ("near cascade", 0, uniforms),
            ("far cascade", 1, far),
            ("spot face", 2, local(true)),
            ("point face 5", 7, local(false)),
        ] {
            let receiver_frame = frame(&only_receiver, &masked, mode);
            let baseline = target.draw_rgba8(receiver_frame)?;
            assert_eq!(target.draw_rgba8(receiver_frame)?, baseline);
            let mixed_frame = with_flat(receiver_frame, &flat_caster);
            let mixed = target.draw_rgba8(mixed_frame)?;
            assert!(sites(&baseline)[1].saturating_sub(sites(&mixed)[1]) > 20);
            if tile >= 2 {
                assert_eq!(local_update(&target), LocalShadowUpdate::Redraw);
                assert!(target.last_lighting_timings().unwrap()[5] > 0.0);
            }
            assert_eq!(target.draw_rgba8(mixed_frame)?, mixed);
            if tile >= 2 {
                assert_eq!(local_update(&target), LocalShadowUpdate::Reuse);
                assert_eq!(target.last_lighting_timings().unwrap()[5], 0.0);
            }
            assert_eq!(target.draw_rgba8(receiver_frame)?, baseline);
            let cutout = target.draw_rgba8(frame(&both, &masked, mode))?;
            let solid = target.draw_rgba8(frame(&both, &opaque, mode))?;
            let [baseline_hole, baseline_shadow] = sites(&baseline);
            let [hole, shadow] = sites(&cutout);
            let [solid_hole, solid_shadow] = sites(&solid);
            println!(
                "{} Vulkan {anti_aliasing:?} {case} clear {baseline_hole}/{baseline_shadow}, cutout {hole}/{shadow}, solid {solid_hole}/{solid_shadow}",
                target.adapter_name()
            );
            assert_eq!(hole, baseline_hole);
            assert!(baseline_shadow.saturating_sub(shadow) > 20);
            assert!(hole.saturating_sub(solid_hole) > 20);
            assert_eq!(shadow, solid_shadow);
            assert_eq!(sample(&cutout, 36, 36), [0, 0, 0, 255]);
            assert!(sample(&cutout, 36, 64)[1] > 0);

            assert_eq!(
                target.draw_rgba8(frame(&with_excluded, &masked, mode))?,
                cutout
            );
            let (buffer, count) = binding(&target, tile).unwrap();
            assert_eq!(count, 2, "{case} must exclude the distant caster");
            if tile >= 2 {
                assert!(target.last_lighting_timings().unwrap()[5] > 0.0);
            }
            assert_eq!(
                target.draw_rgba8(frame(&with_excluded, &masked, mode))?,
                cutout
            );
            assert_eq!(binding(&target, tile), Some((buffer, 2)));
            assert_eq!(target.last_lighting_timings().unwrap()[5], 0.0);

            let mut narrowed = mode;
            let set_projection = |uniforms: &mut LightingUniforms, matrix| match tile {
                0 => uniforms.light_matrix = matrix,
                1 => uniforms.shadow_cascades.far_matrix = matrix,
                _ => uniforms.local_shadows.matrices[tile - 2] = matrix,
            };
            set_projection(&mut narrowed, identity);
            let narrower = target.draw_rgba8(frame(&with_excluded, &masked, narrowed))?;
            assert_eq!(binding(&target, tile), Some((buffer, 1)));
            let mut disjoint = identity;
            disjoint[3][0] = 4.0;
            set_projection(&mut narrowed, disjoint);
            target.draw_rgba8(frame(&with_excluded, &masked, narrowed))?;
            assert!(binding(&target, tile).is_none());
            assert_eq!(
                target.draw_rgba8(frame(&with_excluded, &masked, mode))?,
                cutout
            );
            assert_eq!(binding(&target, tile), Some((buffer, 2)));
            set_projection(&mut narrowed, identity);
            assert_eq!(
                target.draw_rgba8(frame(&only_receiver, &masked, narrowed))?,
                narrower
            );
        }

        let grouped_frame = |active, draws, mode| Frame {
            visibility: Some(VisibilityFrame::with_mesh(view, &grouped, active)),
            ..frame(active, draws, mode)
        };
        let partitioned = ResidentVisibilityInstances::new_partitioned_authored_groups(
            vec![vec![receiver, caster]],
            [1],
        )?;
        let departed = partitioned.with_moved_instances(vec![receiver, excluded])?;
        let full = ResidentVisibilityInstances::new_authored_groups(vec![vec![receiver, caster]])?;
        let full_departed =
            ResidentVisibilityInstances::new_authored_groups(vec![vec![receiver, excluded]])?;
        let flat_left = flat_quad([1.12, 1.32], 0.23, 0.75);
        let edited_flat = flat_left.map(|mut vertex| {
            vertex.position[2] = 0.15;
            vertex
        });
        for (face, mode) in [(2, local(true)), (7, local(false))] {
            let baseline = target.draw_rgba8(grouped_frame(&full, &masked, mode))?;
            let fallback = target.draw_rgba8(grouped_frame(&full_departed, &masked, mode))?;
            assert_ne!(baseline, fallback);
            assert_eq!(
                target.draw_rgba8(grouped_frame(&partitioned, &masked, mode))?,
                baseline
            );
            assert_eq!(binding(&target, face).unwrap().1, 1);
            assert_eq!(
                target.draw_rgba8(grouped_frame(&partitioned, &masked, mode))?,
                baseline
            );
            assert_eq!(target.last_lighting_timings().unwrap()[5], 0.0);
            assert_eq!(
                target.draw_rgba8(grouped_frame(&departed, &masked, mode))?,
                fallback
            );
            assert!(binding(&target, face).is_none());
            assert!(target.last_lighting_timings().unwrap()[5] > 0.0);
            let replaced_material =
                target.draw_rgba8(grouped_frame(&partitioned, &opaque, mode))?;
            assert_ne!(baseline, replaced_material);
            assert_eq!(
                target.draw_rgba8(grouped_frame(&full, &opaque, mode))?,
                replaced_material
            );

            let flat_frame = |active, flat| with_flat(grouped_frame(active, &masked, mode), flat);
            let both_shadows = target.draw_rgba8(flat_frame(&full, &flat_left))?;
            assert_eq!(local_update(&target), LocalShadowUpdate::Redraw);
            let flat_shadow = target.draw_rgba8(flat_frame(&full_departed, &flat_left))?;
            assert_eq!(local_update(&target), LocalShadowUpdate::Redraw);
            let sculpted = target.draw_rgba8(flat_frame(&full_departed, &edited_flat))?;
            assert_eq!(local_update(&target), LocalShadowUpdate::Redraw);
            assert_eq!(sculpted, fallback);
            assert!(sites(&fallback)[0].saturating_sub(sites(&flat_shadow)[0]) > 20);
            assert!(sites(&flat_shadow)[1].saturating_sub(sites(&both_shadows)[1]) > 20);

            for (case, frame, expected) in [
                (
                    "initial",
                    flat_frame(&partitioned, &flat_left),
                    &both_shadows,
                ),
                ("moved", flat_frame(&departed, &flat_left), &flat_shadow),
                ("sculpted", flat_frame(&departed, &edited_flat), &sculpted),
            ] {
                assert_eq!(&target.draw_rgba8(frame)?, expected, "{case}");
                assert_eq!(local_update(&target), LocalShadowUpdate::Redraw, "{case}");
                assert!(target.last_lighting_timings().unwrap()[5] > 0.0, "{case}");
                assert_eq!(&target.draw_rgba8(frame)?, expected, "{case}");
                assert_eq!(local_update(&target), LocalShadowUpdate::Reuse, "{case}");
                assert_eq!(target.last_lighting_timings().unwrap()[5], 0.0, "{case}");
            }
        }

        let mut single = uniforms;
        single.shadow_cascades = Default::default();
        let single_image = target.draw_rgba8(frame(&with_excluded, &masked, single))?;
        assert_eq!(
            target.draw_rgba8(frame(&grown, &masked, single))?,
            single_image
        );
        assert_eq!(binding(&target, 0).unwrap().1, 4);
        for tile in 1..zeph_rhi::INDEXED_SHADOW_TILES {
            assert!(binding(&target, tile).is_none());
        }
        assert_eq!(
            target.draw_rgba8(frame(&with_excluded, &masked, single))?,
            single_image
        );
        assert_eq!(binding(&target, 0).unwrap().1, 2);

        let mut ao = local(false);
        ao.settings[2] = 0.0;
        ao.ao = AoUniform {
            settings: [0.7, 1.0, 0.0, 0.0],
        };
        ao.bloom = [1.0, 1.0, 0.0, 0.0];
        let combined = target.draw_rgba8(frame(&both, &masked, ao))?;
        let times = target.last_lighting_timings().unwrap();
        assert!(
            times.iter().all(|time| time.is_finite() && *time > 0.0),
            "{times:?}"
        );
        let cleared = target.draw_rgba8(frame(&empty, &masked, ao))?;
        assert!(
            cleared
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [0, 0, 0, 255])
        );
        assert_eq!(target.draw_rgba8(frame(&both, &masked, ao))?, combined);

        let front = flat_quad([0.2, 0.6], 0.3, 0.55);
        let back = flat_quad([0.2, 0.6], 0.3, 0.15);
        let mut normals = uniforms;
        normals.settings[2] = 2.0;
        let world = frame(&only_receiver, &masked, normals);
        let indexed_pixels = target.draw_rgba8(world)?;
        let flat_pixels = target.draw_rgba8(with_flat(frame(&empty, &masked, normals), &front))?;
        let mixed_pixels = target.draw_rgba8(with_flat(world, &front))?;
        assert_ne!(
            sample(&indexed_pixels, 84, 36),
            sample(&flat_pixels, 84, 36)
        );
        assert_eq!(sample(&mixed_pixels, 84, 36), sample(&flat_pixels, 84, 36));
        assert_eq!(
            sample(&mixed_pixels, 104, 36),
            sample(&indexed_pixels, 104, 36)
        );
        assert_eq!(target.draw_rgba8(with_flat(world, &back))?, indexed_pixels);

        let mut ao_debug = ao;
        ao_debug.settings[2] = 9.0;
        let world = frame(&only_receiver, &masked, ao_debug);
        let indexed_ao = target.draw_rgba8(world)?;
        let mixed_ao = target.draw_rgba8(with_flat(world, &front))?;
        assert!((64..71).any(|x| (24..48).any(|y| {
            sample(&indexed_ao, x, y)[0].saturating_sub(sample(&mixed_ao, x, y)[0]) > 10
        })));

        let hud_texture = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [0, 255, 0, 255])?;
        let hud_vertices = [
            quad([-0.5, 0.5], 0.9, [1.0, 0.0, 0.0, 1.0]),
            quad([0.0, 0.5], 0.8, [1.0; 4]),
        ]
        .concat();
        let hud_draws = [
            Draw {
                first_vertex: 0,
                vertex_count: 6,
                texture: Some(DrawTexture::ScreenOverlay(None)),
                alpha: AlphaMode::Opaque,
            },
            Draw {
                first_vertex: 6,
                vertex_count: 6,
                texture: Some(DrawTexture::FilteredScreenOverlay(hud_texture)),
                alpha: AlphaMode::Blend,
            },
        ];
        let world = frame(&both, &masked, ao);
        let with_hud = Frame {
            vertices: &hud_vertices,
            visibility: world
                .visibility
                .map(|batch| batch.with_overlay_draws(&hud_draws)),
            ..world
        };
        let pixels = target.draw_rgba8(with_hud)?;
        assert_eq!(sample(&pixels, 45, 12), [255, 0, 0, 255]);
        assert_eq!(sample(&pixels, 75, 12), [0, 255, 0, 255]);
        assert_eq!(sample(&pixels, 36, 64), sample(&combined, 36, 64));
        assert_eq!(target.draw_rgba8(world)?, combined);
        let mut linear = ao;
        linear.settings[2] = 3.0;
        let isolated = frame(&both, &masked, linear);
        assert_eq!(
            target.draw_rgba8(Frame {
                lighting: isolated.lighting,
                ..with_hud
            })?,
            target.draw_rgba8(isolated)?
        );
        target.unload_texture(hud_texture)?;
        assert!(
            target
                .draw_rgba8(with_hud)
                .unwrap_err()
                .to_string()
                .contains("invalid Vulkan texture handle")
        );
        assert_eq!(target.draw_rgba8(world)?, combined);
    }
    Ok(())
}

fn with_flat<'a>(world: Frame<'a>, vertices: &'a [LightingVertex]) -> Frame<'a> {
    Frame {
        lighting: world.lighting.map(|lighting| LightingFrame {
            vertices,
            ..lighting
        }),
        ..world
    }
}
