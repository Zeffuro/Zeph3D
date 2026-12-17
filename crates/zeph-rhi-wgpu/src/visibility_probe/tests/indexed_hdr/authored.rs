use super::*;

#[test]
#[ignore = "requires native wgpu with 4x MSAA"]
fn native_camera_depth_switches_between_wide_and_standard_meshes() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let standard = mesh()?;
    let source = standard.material_vertices().unwrap();
    let mut vertices = vec![source[0]; 65_536];
    vertices.extend_from_slice(source);
    let indices = standard
        .indices()
        .iter()
        .map(|&i| 65_536 + u32::from(i))
        .collect();
    let wide = VisibilityMesh::new_authored(vertices, indices, vec![vec![6, 6]])?;
    let pose = VisibilityInstance {
        center_half_size: [0., 0., 0.25, 1.],
        color: [1.; 4],
    };
    let single = ResidentVisibilityInstances::new(vec![pose])?;
    let grouped = ResidentVisibilityInstances::new_authored_groups(vec![vec![pose]])?;
    let mut uniforms = lighting();
    uniforms.sun[3] = 1.;
    uniforms.bloom[1] = 0.;
    let view = VisibilityView::with_eye(uniforms.camera_matrix, uniforms.eye)?;
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = WgpuOffscreen::new_with_options(
            SIZE,
            Options {
                gpu_timing: false,
                validation: true,
                anti_aliasing,
            },
        )?;
        target.render.visibility.set_wide_culling(false);
        let draws = draws(|texture| target.upload_texture(texture))?;
        let mut reference = None;
        for (mesh, instances, deforming) in [
            (&standard, &single, false),
            (&wide, &grouped, false),
            (&wide, &grouped, true),
            (&standard, &single, false),
        ] {
            let mut frame = Frame {
                draws: &draws,
                lighting: Some(LightingFrame {
                    environment: None,
                    radiance_3d: None,
                    material_decals: None,
                    vertices: &[],
                    uniforms,
                }),
                ..indexed_frame(view, mesh, instances)
            };
            frame.visibility = frame
                .visibility
                .map(|batch| batch.with_deforming_geometry(deforming));
            let image = target.draw_rgba8(frame)?;
            let compact = target
                .render
                .visibility
                .compact_shadows(frame.visibility.unwrap());
            if deforming || mesh.wide_indices().is_none() {
                assert!(!compact);
            } else if std::env::var("ZEPH_COMPACT_SHADOWS").as_deref() == Ok("1") {
                assert!(compact);
            }
            assert_ne!(pixel(&image, 65), [0, 0, 0, 255]);
            assert_eq!(pixel(&image, 90), [0, 0, 0, 255]);
            assert!(image == *reference.get_or_insert_with(|| image.clone()));
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires native wgpu with indirect first instance and 4x MSAA"]
fn native_authored_gpu_culling_preserves_wide_groups_and_resets_counts() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut target = WgpuOffscreen::new_with_options(
        SIZE,
        Options {
            gpu_timing: false,
            validation: true,
            anti_aliasing: AntiAliasing::Msaa4x,
        },
    )?;
    let template = mesh()?;
    let source = template.material_vertices().unwrap();
    let mut vertices = vec![source[0]; 65_536];
    vertices.extend_from_slice(source);
    let indices = template
        .indices()
        .iter()
        .map(|&i| 65_536 + u32::from(i))
        .collect::<Vec<_>>();
    let mut indices = indices.repeat(65);
    indices.copy_within(6..12, 0);
    let mesh = VisibilityMesh::new_authored(vertices, indices, vec![vec![6, 6]; 65])?;
    let materials = draws(|texture| target.upload_texture(texture))?;
    let mut draws = materials.repeat(65);
    for (index, draw) in draws.iter_mut().enumerate() {
        draw.first_vertex = index as u32 * 6;
    }
    // Exercise multi-draw across an empty group, followed by a masked pipeline switch.
    for draw in &mut draws[2..129] {
        draw.alpha = AlphaMode::Opaque;
    }
    let pose = |x, color| VisibilityInstance {
        center_half_size: [x, 0., 0.25, 0.45],
        color,
    };
    let outside = pose(20., [1.; 4]);
    let mut groups = vec![vec![]; 65];
    groups[0] = vec![outside];
    groups[64] = vec![
        outside,
        pose(-0.45, [1., 0., 0., 1.]),
        pose(-0.45, [0., 1., 0., 1.]),
        pose(0.45, [1.; 4]),
    ];
    let original = ResidentVisibilityInstances::new_authored_groups(groups.clone())?;
    let moved = groups[64].drain(..3).collect::<Vec<_>>();
    groups[0].extend(moved);
    let shifted = ResidentVisibilityInstances::new_authored_groups(groups)?;
    let mut groups = vec![vec![]; 65];
    groups[0] = vec![outside];
    groups[64] = vec![outside; 4];
    let culled = ResidentVisibilityInstances::new_authored_groups(groups)?;
    let empty = ResidentVisibilityInstances::new_authored_groups(vec![vec![]; 65])?;
    let uniforms = lighting();
    let view = VisibilityView::with_eye(uniforms.camera_matrix, uniforms.eye)?;
    let scene = LightingFrame {
        environment: None,
        radiance_3d: None,
        material_decals: None,
        vertices: &[],
        uniforms,
    };
    for lighting in [None, Some(scene)] {
        for alpha in [AlphaMode::Mask, AlphaMode::Blend] {
            draws.last_mut().unwrap().alpha = alpha;
            let mut reference = None;
            for (instances, matches_original, visible) in [
                (&original, true, 3),
                (&culled, false, 0),
                (&original, true, 3),
                (&shifted, false, 3),
                (&empty, false, 0),
                (&original, true, 3),
            ] {
                let frame = Frame {
                    draws: &draws,
                    lighting,
                    ..indexed_frame(view, &mesh, instances)
                };
                target.render.visibility.set_wide_culling(false);
                assert!(!target.render.uses_visibility_compute(frame));
                let cpu = target.draw_rgba8(frame)?;
                target.render.visibility.set_wide_culling(true);
                assert!(target.render.uses_visibility_compute(frame));
                let gpu = target.draw_rgba8(frame)?;
                let context = (lighting.is_some(), alpha, matches_original, visible);
                if gpu != cpu {
                    let delta = gpu.iter().zip(&cpu).position(|(a, b)| a != b).unwrap();
                    eprintln!(
                        "First difference at byte {delta} in {context:?}, GPU {} CPU {}",
                        gpu[delta], cpu[delta]
                    );
                }
                if lighting.is_some() {
                    let camera = target.render.indexed_geometry(frame).camera;
                    let counted = camera.single_level_arguments().unwrap().1;
                    crate::visibility::counted::check_selection(
                        &target.render.device,
                        draws.len(),
                        counted,
                    );
                    if let Some((source, Some(counted))) = camera.single_level_arguments() {
                        counted.check_commands(
                            &target.render.device,
                            &target.render.queue,
                            source,
                        )?;
                    }
                }
                assert!(gpu == cpu, "{context:?}");
                assert_eq!(visible_count(&target.render, frame)?, visible);
                let baseline = reference.get_or_insert_with(|| gpu.clone());
                assert_eq!(gpu == *baseline, matches_original);
            }
            draws[64].alpha = if alpha == AlphaMode::Mask {
                AlphaMode::Coverage
            } else {
                AlphaMode::Opaque
            };
        }
    }
    draws.last_mut().unwrap().alpha = AlphaMode::Mask;
    verify_motion(&mut target, &mesh, &draws, scene, &original)
}

fn verify_motion(
    target: &mut WgpuOffscreen,
    mesh: &VisibilityMesh,
    draws: &[Draw],
    scene: LightingFrame<'_>,
    original: &ResidentVisibilityInstances,
) -> Result<()> {
    let uniforms = scene.uniforms;
    let view = VisibilityView::with_eye(uniforms.camera_matrix, uniforms.eye)?;
    let outside = *original.instance(0);
    let mut groups = vec![vec![]; 65];
    groups[0] = vec![outside];
    groups[64] = vec![outside; 4092];
    groups[64].extend_from_slice(&original.as_slice()[2..]);
    let base =
        ResidentVisibilityInstances::new_partitioned_authored_groups(groups.clone(), 4093..4096)?;
    let moved = base.with_pose_updates(&[(4095, [0.2, 0.25, 0.25, 0.3])])?;
    let returned = moved.with_pose_updates(&[(4095, base.instance(4095).center_half_size)])?;
    assert!(returned.same_packed_poses(&base));
    let hidden = moved.with_inactive_slots(&[4095])?;
    let active = hidden.with_inactive_slots(&[])?;
    let hide_red = base.with_pose_updates(&[(4093, outside.center_half_size)])?;
    let hide_green = base.with_pose_updates(&[(4094, outside.center_half_size)])?;
    let mut other_groups = groups.clone();
    other_groups[64][0] = *moved.instance(4095);
    let unrelated =
        ResidentVisibilityInstances::new_partitioned_authored_groups(other_groups, 4093..4096)?
            .with_pose_updates(&[(4094, outside.center_half_size)])?;
    let all_outside = base.with_pose_updates(&[
        (4093, outside.center_half_size),
        (4094, outside.center_half_size),
        (4095, outside.center_half_size),
    ])?;
    let moving = base.with_motion_partition(0..4096)?;
    let quarter = moving.with_pose_updates(&[(3072, moved.instance(4095).center_half_size)])?;
    let wider = moving.with_pose_updates(&[(3071, moved.instance(4095).center_half_size)])?;
    let mut edits = (0..1023)
        .map(|slot| (slot, [40., 0., 0.25, 0.45]))
        .collect::<Vec<_>>();
    edits.push((4095, moved.instance(4095).center_half_size));
    let sparse = moving.with_pose_updates(&edits)?;
    let dense = sparse.with_pose_updates(&[(4093, outside.center_half_size)])?;
    let rebased = dense.with_pose_updates(&[(4094, outside.center_half_size)])?;
    let source =
        zeph_rhi::VisibilityTranslationSource::new(&moving, (0..4096).map(|i| i % 2 == 0))?;
    let translated = source.translated([0.125, 0., 0.])?;
    let reversed = source.translated([-0.125, 0., 0.])?;
    let prefix = groups[64].drain(..4093).collect::<Vec<_>>();
    groups[0].extend(prefix);
    let regrouped =
        ResidentVisibilityInstances::new_partitioned_authored_groups(groups, 4093..4096)?;

    let all = &[4093, 4094, 4095][..];
    let full = Some("dense");
    let span = Some("span");
    let reuse = Some("reuse_or_empty");
    let translation = Some("translated");
    let cases = [
        ("base", &base, all, full),
        ("one edit", &moved, all, span),
        ("return to base", &returned, all, span),
        ("hide red", &hide_red, &[4094, 4095], span),
        ("restore red", &hide_green, &[4093, 4095], span),
        ("repeat sparse", &hide_green, &[4093, 4095], reuse),
        ("restore green", &hide_red, &[4094, 4095], span),
        ("CPU only", &hidden, &[4093, 4094], None),
        ("after CPU", &hide_green, &[4093, 4095], span),
        ("last slot", &moved, all, span),
        ("1024 slots", &quarter, &[3072, 4093, 4094, 4095], span),
        ("reverse span", &moved, all, span),
        ("1025 slots", &wider, &[3071, 4093, 4094, 4095], full),
        ("1024 edits", &sparse, all, full),
        ("1025 edits", &dense, &[4094, 4095], full),
        ("rebased edit", &rebased, &[4095], span),
        ("all outside", &all_outside, &[], full),
        ("reappear", &base, all, span),
        ("hidden", &hidden, &[4093, 4094], None),
        ("reactivated", &active, all, span),
        ("regrouped", &regrouped, all, full),
        ("translation", &translated, all, translation),
        ("reverse translation", &reversed, all, translation),
        ("repeat", &reversed, all, reuse),
        ("restore", &base, all, full),
        ("same base", &hide_red, &[4094, 4095], span),
        ("unrelated base", &unrelated, &[1, 4093, 4095], full),
    ];
    let frame = |instances| Frame {
        draws,
        lighting: Some(scene),
        ..indexed_frame(view, mesh, instances)
    };
    // Keep CPU reference draws out of the consecutive GPU updates.
    target.render.visibility.set_wide_culling(false);
    let mut references = Vec::new();
    for (name, instances, ids, _) in cases {
        let frame = frame(instances);
        assert!(!target.render.uses_visibility_compute(frame));
        references.push(target.draw_rgba8(frame)?);
        assert_eq!(target.render.visibility.direct_visible_ids(), ids, "{name}");
    }
    assert!(references[0] != references[1]);
    assert!(references[0] == references[2]);
    target.render.visibility.set_wide_culling(true);
    for force_dense in [false, true] {
        target.diagnose_visibility_uploads(force_dense);
        for ((name, instances, ids, mode), reference) in cases.into_iter().zip(&references) {
            let frame = frame(instances);
            let compute = instances.slot_active(4095);
            assert_eq!(
                target.render.uses_visibility_compute(frame),
                compute,
                "{name}"
            );
            assert!(
                target.draw_rgba8(frame)? == *reference,
                "{name}, force_dense={force_dense}"
            );
            let expected = if force_dense && (mode == span || mode == translation) {
                full
            } else {
                mode
            };
            assert_eq!(
                target.visibility_upload_sample().map(|(_, mode)| mode),
                expected,
                "{name}, force_dense={force_dense}"
            );
            if compute {
                check_group_slots(&target.render, frame, ids, name)?;
            } else {
                assert_eq!(target.render.visibility.direct_visible_ids(), ids, "{name}");
            }
        }
    }
    Ok(())
}

fn check_group_slots(
    render: &RenderDevice,
    frame: Frame<'_>,
    mut ids: &[u32],
    name: &str,
) -> Result<()> {
    let batch = frame.visibility.unwrap();
    let crate::visibility::IndexedCamera::Indirect {
        storage, arguments, ..
    } = render.indexed_geometry(frame).camera
    else {
        panic!("expected indirect camera draws");
    };
    let aggregate = render.visibility_indirect_arguments(frame).unwrap();
    let candidate_bytes = batch.instance_count() * size_of::<VisibilityInstance>();
    let words = read_words(
        render,
        &[
            (aggregate, 4, 4),
            (arguments, 0, DRAW_BYTES * frame.draws.len() as u64),
            (storage[1], 0, 4 * batch.instance_count() as u64),
            (storage[0], 0, candidate_bytes as u64),
        ],
    )?;
    assert_eq!(words[0] as usize, ids.len());
    let (commands, data) = words[1..].split_at(5 * frame.draws.len());
    let (slots, candidates) = data.split_at(batch.instance_count());
    let candidates: &[VisibilityInstance] = bytemuck::cast_slice(candidates);
    assert_eq!(candidates.len(), batch.instance_count(), "{name}");
    for (slot, candidate) in candidates.iter().enumerate() {
        assert_eq!(
            bytemuck::bytes_of(candidate),
            bytemuck::bytes_of(batch.instance(slot)),
            "{name}, candidate {slot}"
        );
    }
    let mut first_slot = 0;
    let mut first_draw = 0;
    for (&end, &draw_end) in batch
        .resident_instances()
        .unwrap()
        .group_ends()
        .iter()
        .zip(batch.mesh().unwrap().draw_group_ends())
    {
        let count = ids.partition_point(|&id| id < end);
        let start = first_slot as usize;
        assert_eq!(&slots[start..start + count], &ids[..count]);
        for draw in first_draw..draw_end {
            let command = &commands[5 * draw as usize..];
            assert_eq!(
                (command[1], command[4]),
                (count as u32, first_slot),
                "draw {draw}"
            );
        }
        ids = &ids[count..];
        first_slot = end;
        first_draw = draw_end;
    }
    assert!(ids.is_empty());
    Ok(())
}

fn visible_count(render: &RenderDevice, frame: Frame<'_>) -> Result<u32> {
    let arguments = render.visibility_indirect_arguments(frame).unwrap();
    Ok(read_words(render, &[(arguments, 4, 4)])?[0])
}

fn read_words(render: &RenderDevice, regions: &[(&wgpu::Buffer, u64, u64)]) -> Result<Vec<u32>> {
    let readback = render.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Authored visibility readback"),
        size: regions.iter().map(|region| region.2).sum(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = render.device.create_command_encoder(&Default::default());
    let mut destination = 0;
    for &(source, offset, size) in regions {
        encoder.copy_buffer_to_buffer(source, offset, &readback, destination, size);
        destination += size;
    }
    let submission = render.queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    let (sender, receiver) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    render.device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(5)),
    })?;
    receiver.try_recv()??;
    let words = bytemuck::cast_slice(&slice.get_mapped_range()).to_vec();
    readback.unmap();
    Ok(words)
}
