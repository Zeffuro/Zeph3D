use zeph_rhi::{
    DrawTexture, ResidentVisibilityInstances, TextureFormat, TextureUpload, VisibilityBasis,
    VisibilityBasisUpdate, VisibilityFrame, VisibilityInstance, VisibilityMaterialVertex,
    VisibilityMesh, VisibilityView,
};

use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_temporal_shared_affine_reprojects_equal_bounds_and_exact_reset() -> Result<()> {
    verify_affine_reprojection(false)
}

#[test]
#[ignore = "requires a native wgpu adapter with indirect first instance"]
fn viewport_temporal_restores_static_indirect_after_affine_motion() -> Result<()> {
    verify_affine_reprojection(true)
}

fn verify_affine_reprojection(indirect: bool) -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: if indirect {
            wgpu::Features::INDIRECT_FIRST_INSTANCE
        } else {
            wgpu::Features::empty()
        },
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))?;
    let info = adapter.get_info();
    println!("{} ({})", info.name, info.backend.to_str());

    let vertices = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]].map(|[x, y]| {
        VisibilityMaterialVertex {
            position: [x, y, 0.0],
            color: [1.0; 4],
            normal_roughness: [0.0, 0.0, 1.0, 1.5],
            tangent: [1.0, 0.0, 0.0, 1.0],
            emissive_occlusion: [0.2, 0.1, 0.05, 1.0],
            surface: [0.0, 0.5, 0.5, 2.0],
            ..Default::default()
        }
    });
    let mesh =
        VisibilityMesh::new_authored(vertices.to_vec(), vec![0, 1, 2, 0, 2, 3], vec![vec![6]])?;
    let poses = [-0.5, 0.5].map(|x| VisibilityInstance {
        center_half_size: [x, 0.0, 0.5, 0.25],
        color: [1.0; 4],
    });
    let mut group = poses.to_vec();
    if indirect {
        group.insert(
            0,
            VisibilityInstance {
                center_half_size: [4.0, 0.0, 0.5, 0.25],
                color: [1.0; 4],
            },
        );
    }
    let slot = usize::from(indirect);
    let rest = ResidentVisibilityInstances::new_authored_groups(vec![group])?;
    let shift = |resident: &ResidentVisibilityInstances, sign: f32| -> Result<_> {
        resident.with_rest_basis_updates(&[VisibilityBasisUpdate {
            slot,
            bounds: [-0.5, 0.0, 0.5, 0.375],
            basis: Some(VisibilityBasis::from_columns([
                [0.375, sign * 0.125, 0.0],
                [0.0, 0.25, 0.0],
                [0.0, 0.0, 0.25],
            ])?),
        }])
    };
    let first = shift(&rest.with_motion_partition([slot])?, 1.0)?;
    let second = shift(&first, -1.0)?;
    assert!(first.same_packed_poses(&second));
    let reset = second
        .with_rest_basis_updates(&[VisibilityBasisUpdate {
            slot,
            bounds: poses[0].center_half_size,
            basis: None,
        }])?
        .into_static();
    assert!(reset.same_packed_poses(&rest));

    for (hdr, alpha) in [
        (false, AlphaMode::Opaque),
        (false, AlphaMode::Mask),
        (true, AlphaMode::Opaque),
        (true, AlphaMode::Mask),
    ] {
        let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
        viewport.render.visibility.set_wide_culling(indirect);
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
            alpha,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: white,
                metallic_roughness: white,
                normal: white,
                occlusion: white,
                emissive: white,
                samplers: Default::default(),
                separate_uvs: true,
            }),
        }];
        let mut base = super::hdr::world(&[]);
        if !hdr {
            base.lighting = None;
        }
        let view = VisibilityView::new(glam::Mat4::IDENTITY.to_cols_array_2d())?;
        let frame = |resident| Frame {
            draws: &draws,
            visibility: Some(VisibilityFrame::with_mesh(view, &mesh, resident)),
            ..base
        };
        let restored = if indirect { &rest } else { &reset };
        let sequence = [&rest, &first, &second, &second, restored, restored];
        for (i, resident) in sequence.into_iter().enumerate() {
            let frame = frame(resident);
            assert_eq!(
                viewport.render.uses_visibility_compute(frame),
                indirect && matches!(i, 0 | 4 | 5)
            );
            let report = viewport
                .draw_temporal(frame, &[], i != 0, None)?
                .context("affine Temporal AA was unavailable")?;
            assert_eq!(
                report.samples as usize,
                i + 1,
                "TAA HDR {hdr} {alpha:?}, frame {i}"
            );
            if indirect && i == 4 {
                let prior = &viewport.temporal.as_ref().unwrap().prior_instance_poses;
                assert_eq!(prior.len(), 6);
                assert_eq!(prior[0], rest.instance(0).center_half_size);
                assert_eq!(prior[slot], [-0.5, 0.0, 0.5, -4.0]);
                assert_eq!(prior[2], poses[1].center_half_size);
                assert_eq!(prior[3..], second.basis(slot).unwrap().vertex_columns());
            }
        }
        for (i, resident) in sequence.into_iter().enumerate() {
            let frame = frame(resident);
            let history = if hdr {
                viewport.draw_hdr_motion_debug(frame, None, i != 0)?
            } else {
                viewport.draw_ldr_motion_debug(frame, &[], i != 0)?
            };
            assert_eq!(
                history,
                Some(i != 0),
                "motion HDR {hdr} {alpha:?}, frame {i}"
            );
            let image = display(&viewport)?;
            let sample = |point| pixel(&image, EXTENT, point);
            let mover = sample([20, 33]);
            const REJECTED: [u8; 4] = [230, 36, 153, 255];
            const STATIONARY: [u8; 4] = [128, 128, 128, 255];
            let near = |pixel: [u8; 4], reference: [u8; 4]| {
                pixel
                    .into_iter()
                    .zip(reference)
                    .all(|(value, reference)| value.abs_diff(reference) <= 1)
            };
            if i == 0 {
                assert!(
                    near(mover, REJECTED),
                    "HDR {hdr} {alpha:?}, seed: {mover:?}"
                );
            } else {
                let sibling = sample([48, 32]);
                assert!(
                    near(sibling, STATIONARY),
                    "HDR {hdr} {alpha:?}, sibling frame {i}: {sibling:?}"
                );
                if matches!(i, 1 | 2 | 4) {
                    assert!(
                        !near(mover, REJECTED) && !near(mover, STATIONARY),
                        "HDR {hdr} {alpha:?}, moving frame {i}: {mover:?}"
                    );
                } else {
                    assert!(
                        near(mover, STATIONARY),
                        "HDR {hdr} {alpha:?}, held frame {i}: {mover:?}"
                    );
                }
            }
        }
    }
    Ok(())
}
