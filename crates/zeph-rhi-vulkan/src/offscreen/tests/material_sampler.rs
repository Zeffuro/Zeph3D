use zeph_rhi::{TextureAddressMode, TextureFilter, TextureMipFilter};

use super::*;

#[test]
#[ignore = "requires native Vulkan and the validation layer on Windows"]
fn native_material_anisotropy_preserves_oblique_detail_and_reuses_clamped_bindings() -> Result<()> {
    let extent = Extent {
        width: 64,
        height: 64,
    };
    let mut target = VulkanOffscreen::new_with_options(
        extent,
        Options {
            validation: cfg!(target_os = "windows"),
            ..Options::default()
        },
    )?;
    let mips = (0..=8)
        .map(|level| {
            let size = 256 >> level;
            (0..size)
                .flat_map(|y| {
                    let value = if level > 3 {
                        128
                    } else if (y << level) & 8 == 0 {
                        0
                    } else {
                        255
                    };
                    std::iter::repeat_n([value, value, value, 255], size).flatten()
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let texture = target.upload_texture(TextureUpload {
        extent: Extent {
            width: 256,
            height: 256,
        },
        format: TextureFormat::Rgba8Unorm,
        mips: &mips,
    })?;
    let vertices = quad([-1.0, 1.0], 0.5, [0.0, 0.0, 0.0, 1.0]).map(|mut vertex| {
        vertex.uv[0] *= 8.0;
        vertex.uv[1] *= 0.25;
        vertex.normal_roughness = [0.0, 0.0, -1.0, 1.5];
        vertex.view_metallic = [0.0, 0.0, -1.0, 0.0];
        vertex
    });
    let details = [MaterialDetailVertex {
        emissive_occlusion: [1.0, 1.0, 1.0, 0.0],
        ..MaterialDetailVertex::default()
    }; 6];
    let render = |target: &mut VulkanOffscreen, sampler| {
        target.draw_rgba8(Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            material_details: &details,
            material_uvs: &[],
            draws: &[Draw {
                alpha: AlphaMode::Opaque,
                first_vertex: 0,
                vertex_count: 6,
                texture: Some(DrawTexture::DetailedMaterial {
                    base_color: texture,
                    metallic_roughness: texture,
                    normal: texture,
                    occlusion: texture,
                    emissive: texture,
                    separate_uvs: false,
                    samplers: [
                        sampler,
                        TextureSampler::default(),
                        TextureSampler::default(),
                        TextureSampler::default(),
                        sampler,
                    ],
                }),
            }],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        })
    };
    let trilinear = TextureSampler {
        address_u: TextureAddressMode::Repeat,
        address_v: TextureAddressMode::Repeat,
        ..TextureSampler::trilinear()
    };
    let isotropic = render(&mut target, trilinear)?;
    let requested = TextureSampler {
        anisotropy: u16::MAX,
        ..trilinear
    };
    let anisotropic = render(&mut target, requested)?;
    let limit = target.gpu.max_sampler_anisotropy;
    let contrast = |pixels: &[u8]| {
        let rows = (2..30).map(|y| pixels[4 * (y * 64 + 32)]);
        rows.clone().max().unwrap() - rows.min().unwrap()
    };
    let isotropic_contrast = contrast(&isotropic);
    let anisotropic_contrast = contrast(&anisotropic);
    eprintln!(
        "{}: sampler cap {limit}, 32×2 footprint contrast {isotropic_contrast} -> {anisotropic_contrast}",
        target.adapter_name()
    );
    if limit >= 8 {
        assert!(isotropic_contrast <= 4);
        assert!(anisotropic_contrast >= isotropic_contrast + 32);
    } else if limit == 1 {
        assert_eq!(anisotropic, isotropic);
    }

    assert_eq!(
        render(&mut target, trilinear.with_anisotropy(limit))?,
        anisotropic
    );
    let count = if limit > 1 { 2 } else { 1 };
    assert_eq!(target.resources.commands.cached_sampled_sets(), count);
    assert_eq!(target.resources.commands.cached_detail_sets(), count);

    let nearest_mip = TextureSampler {
        mip_filter: TextureMipFilter::Nearest,
        ..trilinear
    };
    assert_eq!(
        render(
            &mut target,
            TextureSampler {
                anisotropy: 16,
                ..nearest_mip
            }
        )?,
        render(&mut target, nearest_mip)?
    );
    assert_eq!(target.resources.commands.cached_sampled_sets(), count + 1);
    assert_eq!(target.resources.commands.cached_detail_sets(), count + 1);
    Ok(())
}

#[test]
#[ignore = "requires native Vulkan and the validation layer on Windows"]
fn native_material_sampler_keeps_min_filter_without_sampling_tail_mips() -> Result<()> {
    let extent = Extent {
        width: 24,
        height: 8,
    };
    let mut target = VulkanOffscreen::new_with_options(
        extent,
        Options {
            validation: cfg!(target_os = "windows"),
            ..Options::default()
        },
    )?;
    let mips = [vec![255, 0, 0, 255, 0, 255, 0, 255], vec![0, 0, 255, 255]];
    let upload = || TextureUpload {
        extent: Extent {
            width: 2,
            height: 1,
        },
        format: TextureFormat::Rgba8Srgb,
        mips: &mips,
    };
    let texture = target.upload_texture(upload())?;
    let no_mips = TextureSampler {
        address_u: TextureAddressMode::Repeat,
        min_filter: TextureFilter::Linear,
        mip_filter: TextureMipFilter::None,
        ..TextureSampler::default()
    };
    let nearest_mip = TextureSampler {
        mip_filter: TextureMipFilter::Nearest,
        ..no_mips
    };
    let vertices = [
        [-1.0, -1.0 / 3.0],
        [-1.0 / 3.0, 1.0 / 3.0],
        [1.0 / 3.0, 1.0],
    ]
    .into_iter()
    .enumerate()
    .flat_map(|(index, bounds)| {
        quad(bounds, 0.5, [0.0, 0.0, 0.0, 1.0]).map(|mut vertex| {
            vertex.uv[0] = 0.4 + (if index == 0 { 0.0 } else { 16.0 }) * vertex.uv[0];
            vertex.normal_roughness = [0.0, 0.0, -1.0, 1.5];
            vertex.view_metallic = [0.0, 0.0, -1.0, 0.0];
            vertex
        })
    })
    .collect::<Vec<_>>();
    let details = [MaterialDetailVertex {
        emissive_occlusion: [1.0, 1.0, 1.0, 0.0],
        ..MaterialDetailVertex::default()
    }; 18];
    let draws = |texture| {
        [no_mips, no_mips, nearest_mip]
            .into_iter()
            .enumerate()
            .map(|(index, emissive_sampler)| Draw {
                alpha: AlphaMode::Opaque,
                first_vertex: (index * 6) as u32,
                vertex_count: 6,
                texture: Some(DrawTexture::DetailedMaterial {
                    base_color: texture,
                    metallic_roughness: texture,
                    normal: texture,
                    occlusion: texture,
                    emissive: texture,
                    separate_uvs: false,
                    samplers: [
                        no_mips,
                        nearest_mip,
                        TextureSampler::default(),
                        TextureSampler::default(),
                        emissive_sampler,
                    ],
                }),
            })
            .collect::<Vec<_>>()
    };
    let initial_draws = draws(texture);
    let frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &vertices,
        material_details: &details,
        material_uvs: &[],
        draws: &initial_draws,
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let pixels = target.draw_rgba8(frame)?;
    let probe = |x: usize| <[u8; 4]>::try_from(&pixels[4 * x..4 * x + 4]).unwrap();
    assert_eq!(probe(4), [255, 0, 0, 255]);
    assert!(matches!(probe(12), [215..=220, 147..=151, 0, 255]));
    assert_eq!(probe(20), [0, 0, 255, 255]);
    assert_eq!(target.draw_rgba8(frame)?, pixels);
    assert_eq!(target.resources.commands.cached_sampled_sets(), 2);
    assert_eq!(target.resources.commands.cached_detail_sets(), 2);

    target.unload_texture(texture)?;
    assert_eq!(target.resources.commands.cached_sampled_sets(), 0);
    assert_eq!(target.resources.commands.cached_detail_sets(), 0);
    assert!(
        target
            .draw_rgba8(frame)
            .unwrap_err()
            .to_string()
            .contains("invalid Vulkan texture handle")
    );
    let replacement = target.upload_texture(upload())?;
    assert_eq!(
        target.draw_rgba8(Frame {
            draws: &draws(replacement),
            ..frame
        })?,
        pixels
    );
    Ok(())
}
