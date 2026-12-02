use zeph_rhi::{
    LocalLightUniform, ResidentVisibilityInstances, TerrainPaint, TextureSampler, VisibilityFrame,
    VisibilityInstance, VisibilityMaterialVertex, VisibilityMesh, VisibilityView,
};

use super::*;

const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];

#[test]
#[ignore = "requires a native wgpu adapter with 4x MSAA"]
fn native_hdr_flat_terrain_preserves_indexed_depth_and_temporal_history() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let vertices = triangles([-1.0, -1.0, 1.0, 1.0]).map(|[x, y]| VisibilityMaterialVertex {
        position: [x, y, 0.0],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        color: [1.0; 4],
        emissive_occlusion: [0.0, 0.0, 0.0, 1.0],
        surface: [0.0, 1.0, 0.5, 2.0],
        ..Default::default()
    });
    let mesh = VisibilityMesh::new_authored(vertices.into(), (0..6).collect(), vec![vec![6]])?;
    let still = VisibilityInstance {
        center_half_size: [-0.68, 0.0, 0.75, 0.12],
        color: GREEN,
    };
    let moving = VisibilityInstance {
        center_half_size: [-0.22, 0.0, 0.75, 0.18],
        color: RED,
    };
    let fixed = ResidentVisibilityInstances::new_authored_groups(vec![vec![still, moving]])?;
    let initial = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![still, moving]],
        [1],
    )?;
    let moved = initial.with_moved_instances(vec![
        still,
        VisibilityInstance {
            center_half_size: [0.32, 0.0, 0.75, 0.18],
            ..moving
        },
    ])?;
    let ground = world_quad([-0.92, -0.92, 0.92, 0.92], 0.25, BLUE);

    for aa in [AntiAliasing::Off, AntiAliasing::Fxaa, AntiAliasing::Msaa4x] {
        let mut viewport =
            WgpuViewport::new_with_anti_aliasing(&adapter, &device, &queue, EXTENT, aa)?;
        assert_eq!(viewport.anti_aliasing(), aa);
        let white = viewport.upload_texture(TextureUpload {
            extent: Extent {
                width: 1,
                height: 1,
            },
            format: TextureFormat::Rgba8Unorm,
            mips: &[vec![255; 4]],
        })?;
        let draws = [Draw {
            first_vertex: 0,
            vertex_count: 6,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: white,
                metallic_roughness: white,
                normal: white,
                occlusion: white,
                emissive: white,
                samplers: [TextureSampler::default(); 5],
                separate_uvs: true,
            }),
            alpha: AlphaMode::Opaque,
        }];
        let solid = [Draw {
            texture: Some(DrawTexture::SolidMaterial { white }),
            ..draws[0]
        }];
        let mixed = |instances, camera_shift| -> Result<_> {
            let mut frame = world(&ground);
            let uniforms = &mut frame.lighting.as_mut().unwrap().uniforms;
            uniforms.camera_matrix[3][0] = camera_shift;
            uniforms.sun[3] = 3.0;
            uniforms.ao.settings = [0.9, 1.0, 0.0, 0.0];
            let view = VisibilityView::with_eye(uniforms.camera_matrix, uniforms.eye)?;
            frame.visibility = Some(VisibilityFrame::with_mesh(view, &mesh, instances));
            frame.draws = &draws;
            Ok(frame)
        };
        let original = mixed(&fixed, 0.0)?;
        viewport.draw(original)?;
        let image = display(&viewport)?;
        let blue = super::super::terrain::texel(&mut viewport, [0, 0, 255, 0])?;
        let uniforms = super::super::terrain::solid_layer();
        let mut unpainted = ground;
        unpainted
            .iter_mut()
            .for_each(|vertex| vertex.albedo_metallic = [0.0; 4]);
        let painted = |frame| Frame {
            terrain: Some(TerrainPaint {
                vertices: 6,
                uniforms: &uniforms,
                textures: [blue; 4],
            }),
            ..with_flat(frame, &unpainted)
        };
        viewport.draw(painted(original))?;
        assert_eq!(image, display(&viewport)?, "texture paint with {aa:?}");
        let solid_frame = |frame| Frame {
            draws: &solid,
            ..frame
        };
        viewport.draw(solid_frame(original))?;
        assert_eq!(image, display(&viewport)?, "solid shading with {aa:?}");
        for (x, channel) in [(25, 0), (10, 1), (35, 2)] {
            assert_dominant(&image, x, channel);
        }
        verify_point_shadow(&mut viewport, original)?;

        if aa == AntiAliasing::Off {
            for alpha in [AlphaMode::Mask, AlphaMode::Coverage] {
                let masked = [Draw { alpha, ..draws[0] }];
                let submission = viewport.draw_with_diagnostics(
                    Frame {
                        draws: &masked,
                        ..original
                    },
                    1,
                )?;
                assert!(!super::ao_depth::samples_ao_depth(
                    submission.graph.unwrap()
                ));
                viewport.draw(original)?;
                assert_eq!(image, display(&viewport)?, "returning from {alpha:?}");
            }
            let mut no_ao = original;
            no_ao.lighting.as_mut().unwrap().uniforms.ao.settings[1] = 0.0;
            viewport.draw(no_ao)?;
            let image = display(&viewport)?;
            viewport.draw(solid_frame(no_ao))?;
            assert_eq!(image, display(&viewport)?, "solid shading without AO");
            verify_ao(&mut viewport, original)?;
            verify_history(
                &mut viewport,
                original,
                mixed(&fixed, 0.25)?,
                "HDR temporal reprojection",
                34,
                None,
            )?;
            verify_history(
                &mut viewport,
                mixed(&initial, 0.0)?,
                mixed(&moved, 0.25)?,
                "HDR shade and indexed velocity",
                50,
                Some(33),
            )?;
            verify_explicit_history(&mut viewport, original, original, 25)?;
            verify_explicit_history(
                &mut viewport,
                mixed(&initial, 0.0)?,
                mixed(&moved, 0.0)?,
                42,
            )?;
            verify_explicit_history(
                &mut viewport,
                solid_frame(mixed(&initial, 0.0)?),
                solid_frame(mixed(&moved, 0.0)?),
                42,
            )?;
            verify_explicit_history(
                &mut viewport,
                painted(mixed(&initial, 0.0)?),
                painted(mixed(&moved, 0.0)?),
                42,
            )?;
            verify_history(
                &mut viewport,
                painted(mixed(&initial, 0.0)?),
                painted(mixed(&moved, 0.25)?),
                "HDR shade and indexed velocity",
                50,
                Some(33),
            )?;
        }
    }
    println!(
        "{}: mixed flat and indexed HDR depth, AO, point shadows and history passed",
        adapter.get_info().name
    );
    Ok(())
}

fn verify_point_shadow(viewport: &mut WgpuViewport, mut frame: Frame<'_>) -> Result<()> {
    let uniforms = &mut frame.lighting.as_mut().unwrap().uniforms;
    uniforms.camera_matrix[2][0] = 6.0;
    uniforms.camera_matrix[3][0] = -1.5;
    frame.visibility.as_mut().unwrap().view =
        VisibilityView::with_eye(uniforms.camera_matrix, uniforms.eye)?;
    uniforms.settings[2] = 12.0;
    let light_z = 1.25;
    let far = 3.0;
    let near = far * 0.01;
    uniforms.local_light_count[0] = 1;
    uniforms.local_lights[0] = LocalLightUniform {
        position_range: [0.0, 0.0, light_z, far],
        color_intensity: [1.0; 4],
        cone: [0.0, 0.0, 1.0, 0.0],
        ..Default::default()
    };
    uniforms.local_shadows.counts[0] = 6;
    // Keep indexed casters in the first tile so the second tile must rebind the flat pipeline.
    uniforms.local_shadows.matrices[..5].fill(Mat4::IDENTITY.to_cols_array_2d());
    uniforms.local_shadows.matrices[5] = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, near / (far - near), -1.0],
        [0.0, 0.0, near * (far - light_z) / (far - near), light_z],
    ];
    let report = viewport.draw_with_diagnostics(frame, 1)?;
    assert!(report.passes.contains(&"Local shadow"));
    let mixed = display(viewport)?;
    assert_eq!(pixel(&mixed, EXTENT, [25, 32]), [0, 0, 0, 255]);
    assert_eq!(pixel(&mixed, EXTENT, [43, 32]), [255; 4]);
    viewport.draw(Frame {
        visibility: None,
        draws: &[],
        ..frame
    })?;
    assert_eq!(pixel(&display(viewport)?, EXTENT, [25, 32]), [255; 4]);
    Ok(())
}

fn verify_ao(viewport: &mut WgpuViewport, mut frame: Frame<'_>) -> Result<()> {
    frame.lighting.as_mut().unwrap().uniforms.settings[2] = 9.0;
    viewport.draw(frame)?;
    let mixed = display(viewport)?;
    viewport.draw(Frame {
        visibility: None,
        draws: &[],
        ..frame
    })?;
    let ground = display(viewport)?;
    assert!((32..40).any(|x| (27..37).any(|y| {
        pixel(&ground, EXTENT, [x, y])[0].saturating_sub(pixel(&mixed, EXTENT, [x, y])[0]) > 10
    })));
    Ok(())
}

fn verify_history(
    viewport: &mut WgpuViewport,
    initial: Frame<'_>,
    moved: Frame<'_>,
    pass: &str,
    red_x: u32,
    revealed_x: Option<u32>,
) -> Result<()> {
    for samples in 1..=TEMPORAL_SAMPLES {
        assert_eq!(submit(viewport, initial, samples > 1)?.samples, samples);
    }
    let report = submit(viewport, moved, true)?;
    assert_eq!(report.samples, TEMPORAL_SAMPLES);
    assert!(report.diagnostics.unwrap().passes.contains(&pass));
    let image = display(viewport)?;
    let history = color_history(viewport)?;
    for (x, channel, count) in [(25, 2, 0x4800), (18, 1, 0x4800), (red_x, 0, 0x4800)] {
        assert_dominant(&image, x, channel);
        assert_eq!(history_pixel(&history, [x, 32])[3], count, "{pass} x={x}");
    }
    if let Some(x) = revealed_x {
        assert_dominant(&image, x, 2);
        assert_eq!(history_pixel(&history, [x, 32])[3], 0x3c00, "{pass} x={x}");
    }
    let lighting = moved.lighting.unwrap();
    let mut edited = lighting.vertices.to_vec();
    edited[0].position[2] += 0.1;
    let edited_frame = Frame {
        lighting: Some(LightingFrame {
            vertices: &edited,
            ..lighting
        }),
        ..moved
    };
    assert_eq!(submit(viewport, edited_frame, true)?.samples, 1);
    Ok(())
}

fn verify_explicit_history(
    viewport: &mut WgpuViewport,
    initial: Frame<'_>,
    moved: Frame<'_>,
    red_x: u32,
) -> Result<()> {
    let mut before = initial.lighting.unwrap().vertices.to_vec();
    before.extend(world_quad([0.0, -0.17, 0.22, 0.17], 0.87, GREEN));
    let mut after = before.clone();
    for vertex in &mut after[6..] {
        vertex.position[0] += 0.42;
    }
    let initial = with_flat(initial, &before);
    let moved = with_flat(moved, &after);
    let clip = |[x, y, z]: [f32; 3]| [x, y, z, 1.0];
    let motion = |current: &[LightingVertex], previous: &[LightingVertex]| {
        current
            .iter()
            .zip(previous)
            .map(|(current, previous)| MotionVertex {
                current_clip: clip(current.position),
                previous_clip: clip(previous.position),
                history_valid: 1,
            })
            .collect::<Vec<_>>()
    };
    let send = |viewport: &mut WgpuViewport, frame, flat: &[MotionVertex], continuous| {
        viewport
            .draw_temporal_hdr_motion(
                frame,
                HdrMotion {
                    flat,
                    materials: &[],
                },
                continuous,
                Some(1),
            )?
            .context("mixed HDR motion was unavailable")
    };
    let held_motion = motion(&before, &before);
    assert!(
        send(
            viewport,
            initial,
            &held_motion[..held_motion.len() - 1],
            false
        )
        .is_err()
    );
    for samples in 1..=TEMPORAL_SAMPLES {
        assert_eq!(
            send(viewport, initial, &held_motion, samples > 1)?.samples,
            samples
        );
    }
    let report = send(viewport, moved, &motion(&after, &before), true)?;
    assert_eq!(report.samples, TEMPORAL_SAMPLES);
    let diagnostics = report.diagnostics.unwrap();
    assert!(diagnostics.passes.contains(&"HDR shade and mixed velocity"));
    let graph = diagnostics.graph.unwrap();
    let shade = graph
        .passes()
        .iter()
        .find(|pass| pass.name() == "shade in linear HDR")
        .unwrap();
    assert!(shade.reads().iter().any(|&(id, usage)| {
        usage == Usage::Vertex && graph.resource(id).unwrap().name() == "HDR flat motion vertices"
    }));
    let image = display(viewport)?;
    let history = color_history(viewport)?;
    for (x, channel, count) in [(49, 1, 0x4800), (34, 2, 0x3c00), (red_x, 0, 0x4800)] {
        assert_dominant(&image, x, channel);
        assert_eq!(history_pixel(&history, [x, 32])[3], count, "x={x}");
    }

    let mut invalid = motion(&after, &after);
    for vertex in &mut invalid[6..] {
        vertex.history_valid = 0;
    }
    assert_eq!(
        send(viewport, moved, &invalid, true)?.samples,
        TEMPORAL_SAMPLES
    );
    let history = color_history(viewport)?;
    assert_eq!(history_pixel(&history, [49, 32])[3], 0x3c00);
    assert_eq!(history_pixel(&history, [red_x, 32])[3], 0x4800);
    assert_eq!(send(viewport, moved, &invalid, false)?.samples, 1);
    assert_eq!(
        history_pixel(&color_history(viewport)?, [red_x, 32])[3],
        0x3c00
    );
    if let Some(paint) = moved.terrain {
        assert_eq!(send(viewport, moved, &invalid, true)?.samples, 2);
        let mut tiled = *paint.uniforms;
        tiled.inverse_tile_sizes[0] = [2.0, 2.0, 0.0, 0.0];
        let updated = Frame {
            terrain: Some(TerrainPaint {
                uniforms: &tiled,
                ..paint
            }),
            ..moved
        };
        assert_eq!(send(viewport, updated, &invalid, true)?.samples, 1);
        assert_eq!(send(viewport, updated, &invalid, true)?.samples, 2);
    }
    Ok(())
}

fn with_flat<'a>(frame: Frame<'a>, vertices: &'a [LightingVertex]) -> Frame<'a> {
    Frame {
        lighting: Some(LightingFrame {
            vertices,
            ..frame.lighting.unwrap()
        }),
        ..frame
    }
}

fn assert_dominant(image: &[u8], x: u32, channel: usize) {
    let rgba = pixel(image, EXTENT, [x, 32]);
    assert!(
        rgba[channel] > rgba[(channel + 1) % 3] && rgba[channel] > rgba[(channel + 2) % 3],
        "x={x}: {rgba:?}"
    );
}
