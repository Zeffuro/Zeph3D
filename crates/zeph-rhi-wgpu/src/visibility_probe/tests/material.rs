use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, TextureAddressMode, TextureFilter, TextureFormat, TextureSampler,
    TextureUpload, VisibilityMaterialVertex,
};

use super::*;

#[test]
#[ignore = "requires native wgpu with 4x MSAA"]
fn native_indexed_standard_shares_stream_depth_and_composites_hud() -> Result<()> {
    use zeph_rhi::Vertex;

    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let extent = Extent {
        width: 96,
        height: 64,
    };
    let view = VisibilityView::new(std::array::from_fn(|i| {
        std::array::from_fn(|j| f32::from(i == j))
    }))?;
    let mesh = VisibilityMesh::new_textured(
        [[-0.6, -0.8], [0.6, -0.8], [0.6, 0.8], [-0.6, 0.8]]
            .map(|[x, y]| VisibilityMaterialVertex {
                position: [x, y, 0.0],
                color: [1.0; 4],
                normal_roughness: [0.0, 0.0, 1.0, 1.5],
                tangent: [1.0, 0.0, 0.0, 1.0],
                surface: [0.0, 0.0, 0.5, 1.0],
                ..Default::default()
            })
            .to_vec(),
        vec![0, 1, 2, 0, 2, 3],
    )?;
    let residents = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.8, 1.0],
        color: [1.0; 4],
    }])?;
    let empty = ResidentVisibilityInstances::new(Vec::new())?;
    let quad = |[left, right]: [f32; 2], [bottom, top]: [f32; 2], depth, color| {
        [
            [left, bottom],
            [right, bottom],
            [right, top],
            [left, bottom],
            [right, top],
            [left, top],
        ]
        .map(|[x, y]| Vertex {
            clip_position: [x, y, depth, 1.0],
            color,
            ..Default::default()
        })
    };
    let vertices = [
        quad([-0.8, -0.35], [-0.55, 0.55], 0.9, [0.0, 1.0, 0.0, 1.0]),
        quad([0.35, 0.8], [-0.55, 0.55], 0.7, [0.0, 0.0, 1.0, 1.0]),
        quad([-0.22, 0.22], [0.2, 0.7], 0.35, [1.0; 4]),
        quad([-0.22, 0.0], [0.2, 0.7], 0.3, [0.0, 0.0, 1.0, 1.0]),
    ]
    .concat();
    let pixel = |pixels: &[u8], x, y| pixels.as_chunks::<4>().0[y * extent.width as usize + x];
    for anti_aliasing in AntiAliasing::SPATIAL {
        let mut target = WgpuOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                gpu_timing: true,
                validation: true,
            },
        )?;
        println!("wgpu {} ({anti_aliasing:?})", target.adapter_name());
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let mut upload = |texel: [u8; 4]| {
            target.upload_texture(TextureUpload {
                extent: Extent {
                    width: 1,
                    height: 1,
                },
                format: TextureFormat::Rgba8Unorm,
                mips: &[texel.to_vec()],
            })
        };
        let red = upload([255, 0, 0, 255])?;
        let white = upload([255; 4])?;
        let green = upload([0, 255, 0, 128])?;
        let draw = |first_vertex, texture, alpha| Draw {
            first_vertex,
            vertex_count: 6,
            texture,
            alpha,
        };
        let indexed = [draw(
            0,
            Some(DrawTexture::DetailedMaterial {
                base_color: red,
                metallic_roughness: white,
                normal: white,
                occlusion: white,
                emissive: white,
                samplers: Default::default(),
                separate_uvs: true,
            }),
            AlphaMode::Opaque,
        )];
        let stream = [
            draw(0, None, AlphaMode::Opaque),
            draw(6, None, AlphaMode::Opaque),
            draw(
                18,
                Some(DrawTexture::ScreenOverlay(None)),
                AlphaMode::Opaque,
            ),
            draw(
                12,
                Some(DrawTexture::FilteredScreenOverlay(green)),
                AlphaMode::Blend,
            ),
        ];
        let batch = VisibilityFrame::with_mesh(view, &mesh, &residents);
        let pure = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &indexed,
            lighting: None,
            visibility: Some(batch),
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
        };
        let mixed = Frame {
            vertices: &vertices,
            visibility: Some(batch.with_stream_draws(&stream)),
            ..pure
        };
        let reference = target.draw_rgba8(pure)?;
        let pixels = target.draw_rgba8(mixed)?;
        assert_eq!(pixel(&pixels, 24, 32), [0, 255, 0, 255]);
        assert!(pixel(&reference, 72, 32)[0] > 120);
        assert_eq!(pixel(&pixels, 72, 32), pixel(&reference, 72, 32));
        assert_eq!(pixel(&pixels, 81, 32), [0, 0, 255, 255]);
        let layered_hud = pixel(&pixels, 44, 16);
        assert!(layered_hud[0] == 0 && layered_hud[1] > 170 && layered_hud[2] > 170);
        let world_hud = pixel(&pixels, 54, 16);
        assert!(world_hud[0] > 80 && world_hud[1] > 170 && world_hud[2] < 50);
        assert!(target.timed_frame(mixed)?.is_finite());
        let culled = target.draw_rgba8(Frame {
            visibility: Some(
                VisibilityFrame::with_mesh(view, &mesh, &empty).with_stream_draws(&stream),
            ),
            ..mixed
        })?;
        assert_eq!(pixel(&culled, 72, 32), [0, 0, 255, 255]);
        assert_eq!(pixel(&culled, 44, 16), layered_hud);
        assert_eq!(target.draw_rgba8(pure)?, reference);
    }
    Ok(())
}

fn material_draws(target: &mut WgpuOffscreen) -> Result<[Draw; 2]> {
    let mut upload = |texels: &[u8]| {
        target.upload_texture(TextureUpload {
            extent: Extent {
                width: (texels.len() / 4) as u32,
                height: 1,
            },
            format: TextureFormat::Rgba8Unorm,
            mips: &[texels.to_vec()],
        })
    };
    let red = upload(&[220, 0, 0, 255])?;
    let green_mask = upload(&[0, 220, 0, 0, 0, 220, 0, 255])?;
    let material = upload(&[255, 255, 255, 255])?;
    let normal = upload(&[128, 128, 255, 255])?;
    let emissive = upload(&[0, 0, 0, 255])?;
    let sampler = TextureSampler {
        address_u: TextureAddressMode::Repeat,
        min_filter: TextureFilter::Nearest,
        mag_filter: TextureFilter::Nearest,
        ..Default::default()
    };
    let texture = |base_color| {
        Some(DrawTexture::DetailedMaterial {
            base_color,
            metallic_roughness: material,
            normal,
            occlusion: material,
            emissive,
            samplers: [
                sampler,
                TextureSampler::default(),
                sampler,
                sampler,
                sampler,
            ],
            separate_uvs: true,
        })
    };
    Ok([
        Draw {
            first_vertex: 0,
            vertex_count: 6,
            alpha: AlphaMode::Opaque,
            texture: texture(red),
        },
        Draw {
            first_vertex: 6,
            vertex_count: 12,
            alpha: AlphaMode::Mask,
            texture: texture(green_mask),
        },
    ])
}

#[test]
#[ignore = "requires a native wgpu GPU with indirect draw and compute timestamps"]
fn native_indexed_material_ranges_match_cpu_fallback() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let extent = Extent {
        width: 96,
        height: 64,
    };
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for (left, right) in [(-0.95, -0.4), (-0.25, 0.25), (0.4, 0.95)] {
        let first = vertices.len() as u16;
        vertices.extend(
            [
                (left, -0.4, 1.0, 1.0),
                (right, -0.4, 2.0, 1.0),
                (right, 0.4, 2.0, 0.0),
                (left, 0.4, 1.0, 0.0),
            ]
            .map(|(x, y, u, v)| VisibilityMaterialVertex {
                position: [x, y, 0.],
                color: [1.; 4],
                uv: [u, v],
                normal_roughness: [0., 0., 1., 1.6],
                tangent: [1., 0., 0., 1.],
                surface: [0., 0., 0.5, 1.],
                metal_normal_uv: [0.25, 0.5, 0.75, 0.5],
                occlusion_emissive_uv: [0.75, 0.5, 0.25, 0.5],
                ..Default::default()
            }),
        );
        indices.extend([2, 0, 1, 0, 2, 3].map(|index| first + index));
    }
    let mesh = VisibilityMesh::new_textured(vertices, indices)?;
    let instances = ResidentVisibilityInstances::new(
        [
            [4., 0., 0.5, 0.25],
            [0., 0., 0.5, 0.9],
            [4., 0., 0.5, 0.25],
            [0., 0.75, 0.5, 0.25],
        ]
        .map(|center_half_size| VisibilityInstance {
            center_half_size,
            color: [1.; 4],
        })
        .to_vec(),
    )?;
    let empty = ResidentVisibilityInstances::new(Vec::new())?;
    let view = |offset| {
        VisibilityView::with_eye(
            [
                [1., 0., 0., 0.],
                [0., 1., 0., 0.],
                [0., 0., 1., 0.],
                [offset, 0., 0., 1.],
            ],
            [0., 0., 1., 0.],
        )
    };
    let clear = [0, 0, 0, 255];
    let pixel = |pixels: &[u8], x, y| pixels.as_chunks::<4>().0[y * extent.width as usize + x];
    for aa in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let (mut gpu, mut cpu) = indexed_targets(extent, aa)?;
        println!("Indexed materials adapter {} ({aa:?})", gpu.adapter_name());
        let mut gpu_draws = material_draws(&mut gpu)?;
        let mut cpu_draws = material_draws(&mut cpu)?;
        let frame = indexed_frame(view(0.)?, &mesh, &instances);
        assert_eq!(
            gpu.measure_visibility(frame.visibility.unwrap(), 0, 1)?
                .visible_ids,
            [1, 3]
        );
        let mut compare = |frame: Frame<'_>, gpu_draws: &[Draw], cpu_draws: &[Draw]| -> Result<_> {
            let pixels = gpu.draw_rgba8(Frame {
                draws: gpu_draws,
                ..frame
            })?;
            assert_eq!(
                cpu.draw_rgba8(Frame {
                    draws: cpu_draws,
                    ..frame
                })?,
                pixels
            );
            Ok(pixels)
        };
        let first = compare(frame, &gpu_draws, &cpu_draws)?;
        assert!(pixel(&first, 19, 32)[0] > 170);
        assert!(pixel(&first, 54, 32)[1] > 170);
        assert_eq!(pixel(&first, 70, 32), clear);
        assert!(pixel(&first, 83, 32)[1] > 170);
        for invisible in [
            indexed_frame(view(10.)?, &mesh, &instances),
            indexed_frame(view(0.)?, &mesh, &empty),
        ] {
            let pixels = compare(invisible, &gpu_draws, &cpu_draws)?;
            assert!(
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|pixel| *pixel == clear)
            );
        }
        assert_eq!(compare(frame, &gpu_draws, &cpu_draws)?, first);

        for draws in [&mut gpu_draws, &mut cpu_draws] {
            draws[0].vertex_count = 12;
            draws[1].first_vertex = 12;
            draws[1].vertex_count = 6;
        }
        let changed = compare(frame, &gpu_draws, &cpu_draws)?;
        assert!(pixel(&changed, 54, 32)[0] > 170);
        assert_eq!(pixel(&changed, 70, 32), clear);
        assert!(pixel(&changed, 83, 32)[1] > 170);

        for draws in [&mut gpu_draws, &mut cpu_draws] {
            draws[0].vertex_count = 18;
        }
        let single = compare(frame, &gpu_draws[..1], &cpu_draws[..1])?;
        assert!(pixel(&single, 70, 32)[0] > 170);
        assert!(pixel(&single, 83, 32)[0] > 170);
    }
    Ok(())
}
