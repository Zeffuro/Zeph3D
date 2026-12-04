use bytemuck::Zeroable;
use zeph_rhi::{
    BufferUpdate, LightingFrame, LightingUniforms, ResidentVisibilityInstances, VisibilityInputs,
    VisibilityLod, VisibilityTranslationSource,
};

use super::{lod::check_visible, translation::check_candidates, *};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_mixed_indexed_lods_preserve_history_only_for_unchanged_tiers() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let feature = wgpu::Features::INDIRECT_FIRST_INSTANCE;
    let available = adapter.features() & feature;
    let mut fallback = None;
    for (features, storage_buffers) in [
        (wgpu::Features::empty(), 4),
        (available, 4),
        (
            available,
            crate::visibility::FUSED_TRANSLATION_STORAGE_BUFFERS,
        ),
    ] {
        if features.is_empty() && fallback.is_some() {
            break;
        }
        if adapter.limits().max_storage_buffers_per_shader_stage < storage_buffers {
            continue;
        }
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: features,
                required_limits: wgpu::Limits {
                    max_storage_buffers_per_shader_stage: storage_buffers,
                    ..Default::default()
                },
                ..Default::default()
            }))?;
        let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
        let gpu = features.contains(feature);
        let images = [
            verify(&mut viewport, gpu, false)?,
            verify(&mut viewport, gpu, true)?,
        ];
        if let Some(expected) = &fallback {
            assert!(expected == &images, "mixed LOD CPU and GPU images differ");
        } else {
            fallback = Some(images);
        }
        println!(
            "{} ({}) mixed LODs, {} with {storage_buffers} storage bindings: LDR/HDR tiers and buffer reset",
            adapter.get_info().name,
            adapter.get_info().backend.to_str(),
            if gpu { "indirect" } else { "direct" }
        );
    }
    Ok(())
}

fn verify(viewport: &mut WgpuViewport, gpu: bool, hdr: bool) -> Result<Vec<u8>> {
    let material = viewport.upload_texture(TextureUpload {
        format: TextureFormat::Rgba8Unorm,
        extent: Extent {
            width: 1,
            height: 1,
        },
        mips: &[vec![255; 4]],
    })?;
    let texture = Some(DrawTexture::DetailedMaterial {
        base_color: material,
        metallic_roughness: material,
        normal: material,
        occlusion: material,
        emissive: material,
        samplers: [TextureSampler::default(); 5],
        separate_uvs: true,
    });
    let part = |indices| {
        VisibilityMesh::new_textured(
            QUAD.map(|[x, y]| VisibilityMaterialVertex {
                position: [x, y, 0.0],
                color: [1.0; 4],
                normal_roughness: [0.0, 0.0, 1.0, 1.5],
                tangent: [1.0, 0.0, 0.0, 1.0],
                emissive_occlusion: [2.0, 2.0, 2.0, 1.0],
                surface: [0.0, 0.0, 0.5, 2.0],
                ..Default::default()
            })
            .to_vec(),
            indices,
        )
    };
    let coarse = |mesh, error, draw_counts| VisibilityLod {
        mesh,
        error,
        draw_counts,
    };
    let left = part(INDICES.to_vec())?
        .with_lods(vec![6], vec![coarse(part(vec![0, 1, 2])?, 0.09, vec![3])])?;
    let right = part([INDICES, INDICES].concat())?.with_lods(
        vec![6, 6],
        vec![
            coarse(
                part([INDICES.as_slice(), &[0, 1, 2]].concat())?,
                0.08,
                vec![6, 3],
            ),
            coarse(part(vec![0, 1, 2, 0, 1, 2])?, 0.13, vec![3, 3]),
        ],
    )?;
    let mesh = VisibilityMesh::new_grouped(vec![
        (left, vec![6]),
        (part(INDICES.to_vec())?, vec![6]),
        (right, vec![6, 6]),
    ])?;
    let draws = std::array::from_fn::<_, 4, _>(|index| Draw {
        first_vertex: index as u32 * 6,
        vertex_count: 6,
        texture,
        alpha: if index == 3 {
            AlphaMode::Mask
        } else {
            AlphaMode::Opaque
        },
    });
    let instance = |center_half_size, color| VisibilityInstance {
        center_half_size,
        color,
    };
    let left = instance([-0.48, 0.0, 0.5, 0.4], RED);
    let right = instance([0.52, 0.0, 0.5, 0.18], BLUE);
    let returning = instance([1.35, 0.0, 0.5, 0.18], [0.0, 1.0, 0.0, 1.0]);
    let residents = ResidentVisibilityInstances::new_grouped(
        vec![vec![left], vec![], vec![right, returning]],
        true,
    )?;
    let empty = ResidentVisibilityInstances::new_grouped(vec![vec![], vec![], vec![]], true)?;
    let frame = |clip, instances, lod| -> Result<_> {
        let view = VisibilityView::with_eye(clip, [0.0, 0.0, 1.0, 1.0])?;
        let mut batch = VisibilityFrame::with_mesh(view, &mesh, instances);
        if lod {
            batch = batch.with_lod_extent(EXTENT);
        }
        Ok(Frame {
            lighting: hdr.then(|| LightingFrame {
                environment: None,
                radiance_3d: None,
                material_decals: None,
                vertices: &[],
                uniforms: LightingUniforms {
                    camera_matrix: clip,
                    light_matrix: IDENTITY,
                    eye: [0.0, 0.0, 1.0, 1.0],
                    sun: [0.0, 0.0, 1.0, 3.0],
                    view_depth: [0.0, 0.0, -1.0, 8.0],
                    ..LightingUniforms::zeroed()
                },
            }),
            ..indexed(batch, &draws)
        })
    };
    let before = frame(IDENTITY, &residents, true)?;
    let mut pulled_back = IDENTITY;
    pulled_back[0][0] = 0.65;
    pulled_back[1][1] = 0.65;
    let after = frame(pulled_back, &residents, true)?;
    for (number, sample, view, expected) in [
        (1, before, false, 2),
        (2, before, true, 2),
        (3, after, true, 3),
    ] {
        let report = submit(viewport, sample, view)?;
        assert_eq!(report.samples, number);
        assert_eq!(report.diagnostics.unwrap().gpu_visibility, gpu);
        if gpu {
            check_visible(viewport, expected)?;
        }
    }
    let state = viewport.temporal.as_ref().unwrap();
    assert_eq!(
        state.prior_instance_poses,
        [
            if gpu { left.center_half_size } else { [0.0; 4] },
            right.center_half_size,
            if gpu {
                returning.center_half_size
            } else {
                [0.0; 4]
            },
        ]
    );
    let history = readback(viewport, &state.history[state.write ^ 1].color, 8)?;
    for ([x, y], count) in [([25, 36], 0x3c00), ([45, 34], 0x4200), ([60, 33], 0x3c00)] {
        let offset = ((y * EXTENT.width + x) * 8 + 6) as usize;
        assert_eq!(
            u16::from_le_bytes(history[offset..offset + 2].try_into()?),
            count
        );
    }
    let image = display(viewport)?;
    assert_eq!(pixel(&image, EXTENT, [19, 27]), BLACK);
    assert_eq!(pixel(&image, EXTENT, [40, 29]), BLACK);
    assert_ne!(pixel(&image, EXTENT, [25, 36]), BLACK);

    for (residents, lod, count) in [
        (&residents, false, 3),
        (&empty, true, 0),
        (&residents, true, 3),
    ] {
        let report = viewport.draw_with_diagnostics(frame(pulled_back, residents, lod)?, 4)?;
        assert_eq!(report.gpu_visibility, gpu);
        if gpu {
            check_visible(viewport, count)?;
        } else if !hdr {
            let indices = if lod {
                if count == 0 { 0 } else { 15 }
            } else {
                30
            };
            assert_eq!(report.vertices, Some(indices));
        }
        let current = display(viewport)?;
        assert_eq!(pixel(&current, EXTENT, [19, 27]) == BLACK, lod);
        assert_eq!(pixel(&current, EXTENT, [40, 29]) == BLACK, lod);
    }
    if gpu && !hdr {
        verify_upload_boundary(viewport, &mesh, &draws, [left, right])?;
    }
    Ok(image)
}

fn verify_upload_boundary(
    viewport: &mut WgpuViewport,
    mesh: &VisibilityMesh,
    draws: &[Draw],
    [left, right]: [VisibilityInstance; 2],
) -> Result<()> {
    let view = VisibilityView::with_eye(IDENTITY, [0.0, 0.0, 1.0, 1.0])?;
    for (count, uses_fill) in [(256, false), (257, true)] {
        let hidden = VisibilityInstance {
            center_half_size: [5.0, 0.0, 0.5, 0.18],
            ..left
        };
        let mut group = vec![hidden; count - 1];
        group[0] = left;
        let base =
            ResidentVisibilityInstances::new_grouped(vec![group, vec![], vec![right]], true)?;
        let source = VisibilityTranslationSource::new(&base, (0..count).map(|id| id % 2 != 0))?;
        let still = source.translated([0.0; 3])?;
        let moved = source.translated([0.0625, 0.0, 0.0])?;
        let paused = source.translated([0.0625, 0.0, 0.0])?;
        for (step, snapshot) in [&still, &moved, &paused].into_iter().enumerate() {
            let batch = VisibilityFrame::with_mesh(view, mesh, snapshot).with_lod_extent(EXTENT);
            let frame = indexed(batch, draws);
            if uses_fill && step == 1 {
                let render = &mut viewport.render;
                render.prepare_offscreen(EXTENT, frame, zeph_rhi::FrameOutput::Color)?;
                let mut abandoned = render.device.create_command_encoder(&Default::default());
                render.encode_visibility(&mut abandoned, frame);
            }
            assert!(viewport.draw_with_diagnostics(frame, 1)?.gpu_visibility);
            let update = viewport.render.visibility_inputs(frame).camera;
            match (uses_fill, step) {
                (_, 2) => assert!(matches!(
                    update,
                    VisibilityInputs::Indirect {
                        instances: BufferUpdate::Resident,
                        ..
                    }
                )),
                (true, _) => assert!(
                    matches!(update, VisibilityInputs::TranslatedIndirect { source, .. }
                    if source == if step == 0 { BufferUpdate::Upload } else { BufferUpdate::Resident })
                ),
                (false, _) => assert!(matches!(
                    update,
                    VisibilityInputs::Indirect {
                        instances: BufferUpdate::Upload,
                        ..
                    }
                )),
            }
            check_visible(viewport, 2)?;
            check_candidates(viewport, frame, snapshot.as_slice())?;
        }

        let dense_still = base.with_moved_instances(still.as_slice().to_vec())?;
        let dense_moved = base.with_moved_instances(moved.as_slice().to_vec())?;
        let dense_paused = base.with_moved_instances(paused.as_slice().to_vec())?;
        let translated = resolved_history(viewport, mesh, draws, view, [&still, &moved, &paused])?;
        let dense = resolved_history(
            viewport,
            mesh,
            draws,
            view,
            [&dense_still, &dense_moved, &dense_paused],
        )?;
        for (plane, translated, dense) in [
            ("resolve", &translated.0, &dense.0),
            ("history", &translated.1, &dense.1),
        ] {
            assert_eq!(translated.len(), dense.len());
            let first = translated.iter().zip(dense).position(|(a, b)| a != b);
            assert!(
                first.is_none(),
                "mixed LOD {plane} differs at byte {first:?} with {count} candidates"
            );
        }
        println!(
            "{count} mixed LOD candidates: exact animated resolve and history, paused upload reused"
        );
    }
    Ok(())
}

fn resolved_history(
    viewport: &mut WgpuViewport,
    mesh: &VisibilityMesh,
    draws: &[Draw],
    view: VisibilityView,
    poses: [&ResidentVisibilityInstances; 3],
) -> Result<(Vec<u8>, Vec<u8>)> {
    viewport.clear_temporal();
    let empty = ResidentVisibilityInstances::new_grouped(vec![vec![], vec![], vec![]], true)?;
    let batch = VisibilityFrame::with_mesh(view, mesh, &empty).with_lod_extent(EXTENT);
    viewport.draw(indexed(batch, draws))?;
    for (step, snapshot) in poses.into_iter().enumerate() {
        let batch = VisibilityFrame::with_mesh(view, mesh, snapshot).with_lod_extent(EXTENT);
        let report = submit(viewport, indexed(batch, draws), step != 0)?;
        assert_eq!(usize::from(report.samples), step + 1);
    }
    let state = viewport.temporal.as_ref().unwrap();
    let history = readback(viewport, &state.history[state.write ^ 1].color, 8)?;
    Ok((display(viewport)?, history))
}
