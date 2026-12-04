use bytemuck::Zeroable;
use zeph_rhi::{LightingFrame, LightingUniforms, ResidentVisibilityInstances};

use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_mixed_indexed_matches_cpu_compaction_and_shadows() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let feature = wgpu::Features::INDIRECT_FIRST_INSTANCE;
    let mut fallback = None;
    for features in [wgpu::Features::empty(), adapter.features() & feature] {
        if features.is_empty() && fallback.is_some() {
            break;
        }
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: features,
                ..Default::default()
            }))?;
        let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
        let gpu = features.contains(feature);
        let images = verify_mixed(&mut viewport, gpu)?;
        if let Some(expected) = &fallback {
            assert_eq!(expected, &images);
        } else {
            fallback = Some(images);
        }
        println!(
            "{} ({}) mixed {}: LDR, HDR, temporal history and shadow atlas verified",
            adapter.get_info().name,
            adapter.get_info().backend.to_str(),
            if gpu { "indirect" } else { "direct" }
        );
    }
    Ok(())
}

fn verify_mixed(viewport: &mut WgpuViewport, gpu: bool) -> Result<[Vec<u8>; 5]> {
    let white = viewport.upload_texture(TextureUpload {
        format: TextureFormat::Rgba8Unorm,
        extent: Extent {
            width: 1,
            height: 1,
        },
        mips: &[vec![255; 4]],
    })?;
    let texture = Some(DrawTexture::DetailedMaterial {
        base_color: white,
        metallic_roughness: white,
        normal: white,
        occlusion: white,
        emissive: white,
        samplers: [TextureSampler::default(); 5],
        separate_uvs: true,
    });
    let part = |left, indices: &[u16]| {
        VisibilityMesh::new_textured(
            [[left, -1.0], [1.0, -1.0], [1.0, 1.0], [left, 1.0]]
                .map(|[x, y]| VisibilityMaterialVertex {
                    position: [x, y, 0.0],
                    color: [1.0; 4],
                    normal_roughness: [0.0, 0.0, 1.0, 1.5],
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    emissive_occlusion: [2.0, 2.0, 2.0, 1.0],
                    surface: [0.0, 0.0, 0.5, 2.0],
                    ..Default::default()
                })
                .to_vec(),
            indices.to_vec(),
        )
    };
    let mesh = VisibilityMesh::new_grouped(vec![
        (part(-1.0, &INDICES)?, vec![3, 3]),
        (part(-1.0, &INDICES[..3])?, vec![3]),
        (part(0.0, &INDICES)?, vec![6]),
    ])?;
    let draws = std::array::from_fn::<_, 4, _>(|index| Draw {
        first_vertex: index as u32 * 3,
        vertex_count: if index == 3 { 6 } else { 3 },
        texture,
        alpha: if index == 1 {
            AlphaMode::Mask
        } else {
            AlphaMode::Opaque
        },
    });

    let instance = |x, z, color| VisibilityInstance {
        center_half_size: [x, 0.0, z, 0.25],
        color,
    };
    let red = instance(-0.5, 0.4, RED);
    let blue = instance(0.5, 0.6, BLUE);
    let caster = instance(1.6, 0.8, [1.0; 4]);
    let remote = instance(-4.0, 0.6, [1.0; 4]);
    let residents = ResidentVisibilityInstances::new_grouped(
        vec![vec![red, remote], vec![], vec![blue, caster]],
        true,
    )?;
    let full = ResidentVisibilityInstances::new_grouped(
        vec![vec![red], vec![], vec![blue, caster]],
        true,
    )?;
    let empty = ResidentVisibilityInstances::new_grouped(vec![vec![], vec![], vec![]], true)?;
    let mut moved = residents.as_slice().to_vec();
    moved[2].center_half_size[0] += 0.0625;
    let moved = residents.with_moved_instances(moved)?;
    let view = VisibilityView::with_eye(IDENTITY, [0.0, 0.0, 1.0, 1.0])?;
    let frame = |instances| indexed(VisibilityFrame::with_mesh(view, &mesh, instances), &draws);

    let compare_count = |viewport: &mut WgpuViewport, expected| -> Result<()> {
        crate::viewport::tests::poll_until(std::time::Duration::from_secs(5), || {
            let Some(sample) = viewport.poll_gpu_diagnostics()? else {
                return Ok(false);
            };
            assert_eq!(sample.visible_instances, Some(expected));
            Ok(true)
        })
    };
    let mut ordinary = Vec::new();
    for (instances, count) in [(&residents, 2), (&empty, 0), (&full, 2), (&residents, 2)] {
        let report = viewport.draw_with_diagnostics(frame(instances), 1)?;
        assert_eq!(report.gpu_visibility, gpu);
        if gpu {
            compare_count(viewport, count)?;
        } else {
            assert_eq!(report.vertices, Some(count as usize * 6));
        }
        let image = display(viewport)?;
        if count == 0 {
            assert!(image.as_chunks::<4>().0.iter().all(|rgba| *rgba == BLACK));
        } else {
            assert!(pixel(&image, EXTENT, [17, 32])[0] > 170);
            assert!(pixel(&image, EXTENT, [53, 32])[2] > 170);
            assert_eq!(pixel(&image, EXTENT, [45, 32]), BLACK);
            if ordinary.is_empty() {
                ordinary = image;
            } else {
                assert_eq!(image, ordinary);
            }
        }
    }

    let temporal = |viewport: &mut WgpuViewport, [start, end]: [Frame<'_>; 2]| -> Result<_> {
        assert_eq!(submit(viewport, start, false)?.samples, 1);
        assert_eq!(submit(viewport, start, true)?.samples, 2);
        let report = submit(viewport, end, true)?;
        assert_eq!(report.samples, 3);
        assert_eq!(report.diagnostics.unwrap().gpu_visibility, gpu);
        let state = viewport.temporal.as_ref().unwrap();
        let poses = &state.prior_instance_poses;
        assert_eq!(poses[if gpu { 2 } else { 1 }], blue.center_half_size);
        let pixels = readback(viewport, &state.history[state.write ^ 1].color, 8)?;
        let offset = ((32 * EXTENT.width + 53) * 8 + 6) as usize;
        assert_eq!(
            u16::from_le_bytes(pixels[offset..offset + 2].try_into()?),
            0x4200
        );
        display(viewport)
    };
    let ldr_temporal = temporal(viewport, [frame(&residents), frame(&moved)])?;

    let mut light = LightingUniforms {
        camera_matrix: IDENTITY,
        light_matrix: IDENTITY,
        eye: [0.0, 0.0, 1.0, 1.0],
        sun: [0.0, 0.0, 1.0, 3.0],
        view_depth: [0.0, 0.0, -1.0, 8.0],
        ..LightingUniforms::zeroed()
    };
    light.light_matrix[0][0] = 0.5;
    let hdr = |instances, uniforms| Frame {
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            vertices: &[],
            uniforms,
        }),
        ..frame(instances)
    };
    viewport.draw(hdr(&residents, light))?;
    let hdr_ordinary = display(viewport)?;
    let hdr_temporal = temporal(viewport, [hdr(&residents, light), hdr(&moved, light)])?;

    light.settings[2] = 1.0;
    let mut atlas = Vec::new();
    for instances in [&full, &residents, &full] {
        let report = viewport.draw_with_diagnostics(hdr(instances, light), 1)?;
        assert_eq!(report.indexed_shadow_instances, Some(3));
        if gpu {
            compare_count(viewport, 2)?;
        }
        let image = display(viewport)?;
        assert!(pixel(&image, EXTENT, [24, 32])[0] > 100);
        assert_eq!(pixel(&image, EXTENT, [37, 32]), BLACK);
        assert!(pixel(&image, EXTENT, [43, 32])[0] > 100);
        assert!(pixel(&image, EXTENT, [59, 32])[0] > 100);
        if atlas.is_empty() {
            atlas = image;
        } else {
            assert_eq!(image, atlas);
        }
    }
    Ok([ordinary, ldr_temporal, hdr_ordinary, hdr_temporal, atlas])
}
