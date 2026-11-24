use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, TextureAddressMode, TextureFilter, TextureFormat, TextureSampler,
    TextureUpload, VisibilityMaterialVertex,
};

use super::*;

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
