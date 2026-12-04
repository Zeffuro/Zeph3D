use bytemuck::Zeroable;
use zeph_rhi::{
    AlphaMode, AoUniform, Draw, DrawTexture, LightingFrame, LightingUniforms, TextureFilter,
    TextureFormat, TextureHandle, TextureSampler, TextureUpload, VisibilityMaterialVertex,
};

use super::*;
use crate::WgpuViewport;

mod weighted;

const SIZE: Extent = Extent {
    width: 96,
    height: 48,
};
const BLACK: [u8; 4] = [0, 0, 0, 255];

#[test]
#[ignore = "requires a native wgpu GPU with indirect draw and compute timestamps"]
fn native_indexed_blends_sort_test_depth_and_stay_linear_in_hdr() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let ldr = mesh(true, 1.)?;
    let hdr = mesh(true, 4.)?;
    let blend_only = mesh(false, 4.)?;
    let instances = ResidentVisibilityInstances::new(
        [0.25, 0.5]
            .map(|z| VisibilityInstance {
                center_half_size: [0., 0., z, 1.],
                color: [1., 1., 1., 0.8],
            })
            .to_vec(),
    )?;
    let empty = ResidentVisibilityInstances::new(Vec::new())?;
    let coincident = ResidentVisibilityInstances::new(
        [0.8, 0.8, 0.]
            .map(|alpha| VisibilityInstance {
                center_half_size: [0., 0., 0.25, 1.],
                color: [1., 1., 1., alpha],
            })
            .to_vec(),
    )?;
    for aa in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let (mut gpu, mut cpu) = indexed_targets(SIZE, aa)?;
        let gpu_draws = draws(|texture| gpu.upload_texture(texture))?;
        let cpu_draws = draws(|texture| cpu.upload_texture(texture))?;
        for (mesh, hdr, ao) in [
            (&ldr, false, false),
            (&hdr, true, false),
            (&hdr, true, true),
        ] {
            let frame = |direction| make_frame(mesh, &instances, direction, hdr, ao);
            let mut compare = |frame: Frame<'_>| -> Result<_> {
                let gpu_frame = Frame {
                    draws: &gpu_draws,
                    ..frame
                };
                assert!(gpu.render.uses_visibility_compute(gpu_frame));
                let gpu_image = gpu.draw_rgba8(gpu_frame)?;
                assert_eq!(
                    cpu.draw_rgba8(Frame {
                        draws: &cpu_draws,
                        ..frame
                    })?,
                    gpu_image
                );
                Ok(gpu_image)
            };
            let forward = compare(frame(1.)?)?;
            let reverse = compare(frame(-1.)?)?;
            let warm = expected(hdr, false);
            let cool = expected(hdr, true);
            assert_pixel(pixel(&forward, 48), cool);
            assert_pixel(pixel(&reverse, 48), warm);
            let solid_green = [0, encode(if hdr { 4. } else { 1. }, hdr), 0, 255];
            assert_pixel(pixel(&forward, 25), solid_green);
            assert_pixel(pixel(&forward, 78), solid_green);
            assert_pixel(pixel(&forward, 66), cool);
            assert_ne!(pixel(&forward, 48), pixel(&reverse, 48));
            println!(
                "{} {aa:?}, HDR {hdr}, AO {ao}: far-to-near {:?} / {:?}, opaque and mask {:?} / {:?}, cutout hole {:?}",
                gpu.adapter_name(),
                pixel(&forward, 48),
                pixel(&reverse, 48),
                pixel(&forward, 25),
                pixel(&forward, 78),
                pixel(&forward, 66),
            );
        }

        let only = make_frame(&blend_only, &instances, 1., true, true)?;
        let gpu_only = Frame {
            draws: &gpu_draws[..2],
            ..only
        };
        assert!(!gpu.render.uses_visibility_compute(gpu_only));
        let image = gpu.draw_rgba8(gpu_only)?;
        assert_eq!(
            cpu.draw_rgba8(Frame {
                draws: &cpu_draws[..2],
                ..only
            })?,
            image
        );
        assert_pixel(pixel(&image, 48), expected(true, true));
        let packed = make_frame(&blend_only, &coincident, 1., true, true)?;
        let packed_gpu = Frame {
            draws: &gpu_draws[..2],
            ..packed
        };
        let ordered = gpu.draw_rgba8(packed_gpu)?;
        assert_eq!(
            cpu.draw_rgba8(Frame {
                draws: &cpu_draws[..2],
                ..packed
            })?,
            ordered
        );
        let a = 0.5 * 0.8 * 128. / 255.;
        let remaining = (1.0_f32 - a).powi(2);
        let blue = 4. * (1. - remaining);
        assert_pixel(
            pixel(&ordered, 48),
            [encode(blue * remaining, true), 0, encode(blue, true), 255],
        );
        let work = gpu.render.indexed_blend_work(packed_gpu).unwrap();
        assert_eq!((work.runs, work.instances), (2, 6));
        assert_eq!(gpu.draw_rgba8(gpu_only)?, image);
        let mut atlas = gpu_only;
        atlas.lighting.as_mut().unwrap().uniforms.settings[2] = 1.;
        let no_shadows = gpu.draw_rgba8(atlas)?;
        let blank_atlas = gpu.draw_rgba8(Frame {
            visibility: Some(VisibilityFrame::with_mesh(
                only.visibility.unwrap().view,
                &blend_only,
                &empty,
            )),
            ..atlas
        })?;
        assert_eq!(no_shadows, blank_atlas);

        let raster_only = Frame {
            lighting: None,
            ..gpu_only
        };
        let raster_image = gpu.draw_rgba8(raster_only)?;
        assert_ne!(pixel(&raster_image, 48), BLACK);
        assert_eq!(
            gpu.draw_rgba8(Frame {
                visibility: Some(VisibilityFrame::with_mesh(
                    only.visibility.unwrap().view,
                    &blend_only,
                    &empty
                )),
                ..raster_only
            })?
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|&&pixel| pixel != BLACK)
            .count(),
            0
        );
        assert_eq!(gpu.draw_rgba8(raster_only)?, raster_image);
        verify_viewport(&gpu, &hdr, &blend_only, &instances, &empty, true)?;
        verify_viewport(&cpu, &hdr, &blend_only, &instances, &empty, false)?;
    }
    Ok(())
}

fn verify_viewport(
    target: &WgpuOffscreen,
    mixed: &VisibilityMesh,
    blend_only: &VisibilityMesh,
    instances: &ResidentVisibilityInstances,
    empty: &ResidentVisibilityInstances,
    gpu: bool,
) -> Result<()> {
    let render = &target.render;
    let mut viewport = WgpuViewport::new_with_anti_aliasing(
        &render.adapter,
        &render.device,
        &render.queue,
        SIZE,
        target.anti_aliasing(),
    )?;
    let materials = draws(|texture| viewport.upload_texture(texture))?;
    let input = |mesh, instances, count| {
        let mut frame = make_frame(mesh, instances, 1., true, true)?;
        frame.lighting.as_mut().unwrap().uniforms.sun[3] = 1.0;
        Ok::<_, anyhow::Error>(Frame {
            draws: &materials[..count],
            ..frame
        })
    };
    crate::gpu_errors(&render.device, "validating indexed blend viewport", || {
        let mixed = viewport.draw_with_diagnostics(input(mixed, instances, 4)?, 1)?;
        assert_eq!(mixed.gpu_visibility, gpu);
        assert_eq!(mixed.indexed_shadow_instances, Some(2));
        assert_eq!(mixed.blended_draw_calls, 4);
        assert_eq!(mixed.indexed_blend_instances, Some(4));
        assert_eq!(mixed.masked_draw_calls, 1);
        assert_eq!(mixed.draw_calls, 11);
        assert_eq!(mixed.vertices, (!gpu).then_some(99));
        assert!(viewport.resize(Extent {
            width: 98,
            height: 46
        })?);
        for (id, residents, runs) in [(2, instances, 4), (3, empty, 0), (4, instances, 4)] {
            let blend = viewport.draw_with_diagnostics(input(blend_only, residents, 2)?, id)?;
            assert!(!blend.gpu_visibility);
            assert_eq!(blend.indexed_shadow_instances, Some(0));
            assert_eq!(blend.blended_draw_calls, runs);
            assert_eq!(blend.indexed_blend_instances, Some(runs));
            assert_eq!(blend.draw_calls, 1 + runs);
            assert_eq!(blend.vertices, Some(3 + 6 * runs));
        }
        Ok::<_, anyhow::Error>(())
    })??;
    Ok(())
}

fn make_frame<'a>(
    mesh: &'a VisibilityMesh,
    instances: &'a ResidentVisibilityInstances,
    direction: f32,
    hdr: bool,
    ao: bool,
) -> Result<Frame<'a>> {
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let mut camera = identity;
    camera[0][0] = direction;
    camera[2][2] = direction;
    camera[3][2] = (1. - direction) * 0.5;
    let view = VisibilityView::with_eye(camera, [0., 0., -1., 0.])?;
    Ok(Frame {
        lighting: hdr.then_some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            vertices: &[],
            uniforms: LightingUniforms {
                camera_matrix: camera,
                light_matrix: identity,
                eye: [0., 0., -1., 1.],
                sun: [0., 0., 1., 0.],
                ao: AoUniform {
                    settings: if ao { [1., 1., 0., 0.] } else { [0.; 4] },
                },
                ..LightingUniforms::zeroed()
            },
        }),
        ..indexed_frame(view, mesh, instances)
    })
}

fn mesh(mixed: bool, emission: f32) -> Result<VisibilityMesh> {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let ranges = [
        (-0.75, 0.75, 0., 0.5),
        (-0.75, 0.75, 0.14, 0.5),
        (-0.62, -0.36, 0.30, 1.),
        (0.28, 0.72, 0.30, 1.),
    ];
    for &(left, right, z, alpha) in &ranges[..if mixed { 4 } else { 2 }] {
        let first = vertices.len() as u16;
        vertices.extend(
            [
                (left, -0.65, 0.),
                (right, -0.65, 1.),
                (right, 0.65, 1.),
                (left, 0.65, 0.),
            ]
            .map(|(x, y, u)| VisibilityMaterialVertex {
                position: [x, y, z],
                color: [1., 1., 1., alpha],
                uv: [u, 0.5],
                normal_roughness: [0., 0., -1., 1.5],
                surface: [1., 0., 0.5, 0.],
                emissive_occlusion: [emission, emission, emission, 0.],
                ..Default::default()
            }),
        );
        indices.extend([0, 1, 2, 0, 2, 3].map(|index| first + index));
    }
    VisibilityMesh::new_textured(vertices, indices)
}

fn draws(mut upload: impl FnMut(TextureUpload<'_>) -> Result<TextureHandle>) -> Result<[Draw; 4]> {
    let mut texture = |pixels: &[u8]| {
        upload(TextureUpload {
            extent: Extent {
                width: pixels.len() as u32 / 4,
                height: 1,
            },
            format: TextureFormat::Rgba8Unorm,
            mips: &[pixels.to_vec()],
        })
    };
    let glass = texture(&[0, 0, 0, 128])?;
    let solid = texture(&[0, 0, 0, 255])?;
    let mask = texture(&[0, 0, 0, 0, 0, 0, 0, 255])?;
    let packed = texture(&[255; 4])?;
    let red = texture(&[255, 0, 0, 255])?;
    let blue = texture(&[0, 0, 255, 255])?;
    let green = texture(&[0, 255, 0, 255])?;
    let sampler = TextureSampler {
        min_filter: TextureFilter::Nearest,
        mag_filter: TextureFilter::Nearest,
        ..Default::default()
    };
    let materials = [
        (AlphaMode::Blend, glass, red),
        (AlphaMode::Blend, glass, blue),
        (AlphaMode::Opaque, solid, green),
        (AlphaMode::Mask, mask, green),
    ];
    Ok(std::array::from_fn(|range| {
        let (alpha, base_color, emissive) = materials[range];
        Draw {
            first_vertex: range as u32 * 6,
            vertex_count: 6,
            alpha,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color,
                metallic_roughness: packed,
                normal: packed,
                occlusion: packed,
                emissive,
                samplers: [sampler; 5],
                separate_uvs: true,
            }),
        }
    }))
}

fn pixel(bytes: &[u8], x: usize) -> [u8; 4] {
    bytes.as_chunks::<4>().0[24 * SIZE.width as usize + x]
}

fn assert_pixel(actual: [u8; 4], expected: [u8; 4]) {
    assert!(
        actual
            .into_iter()
            .zip(expected)
            .all(|(a, e)| a.abs_diff(e) <= 1),
        "pixel {actual:?}, expected {expected:?}"
    );
}

fn expected(hdr: bool, blue_near: bool) -> [u8; 4] {
    let a: f32 = 0.5 * 0.8 * 128. / 255.;
    let remaining = 1. - a;
    let near = a * (1. + remaining.powi(2)) * if hdr { 4. } else { 1. };
    let far = near * remaining;
    let (red, blue) = if blue_near { (far, near) } else { (near, far) };
    [encode(red, hdr), 0, encode(blue, hdr), 255]
}

fn encode(linear: f32, hdr: bool) -> u8 {
    let linear = if hdr {
        linear * (2.51 * linear + 0.03) / (linear * (2.43 * linear + 0.59) + 0.14)
    } else {
        linear
    };
    let srgb = 1.055 * linear.clamp(0., 1.).powf(1. / 2.4) - 0.055;
    (255. * srgb).round() as u8
}
