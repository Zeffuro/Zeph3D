use anyhow::Result;
use zeph_rhi::{
    AntiAliasing, Draw, DrawTexture, Extent, Frame, MaterialDetailVertex, Options,
    TextureAddressMode, TextureFilter, TextureFormat, TextureHandle, TextureMipFilter,
    TextureSampler, TextureUpload, Vertex,
};

use crate::WgpuOffscreen;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_detail_maps_apply_each_role_and_reject_stale_handles() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let extent = Extent {
            width: 16,
            height: 16,
        };
        let mut target = WgpuOffscreen::new_with_options(
            extent,
            Options {
                validation: true,
                anti_aliasing,
                ..Default::default()
            },
        )?;
        println!(
            "{} effective {}",
            target.adapter_name(),
            target.anti_aliasing().as_str()
        );
        let upload = |target: &mut WgpuOffscreen, texel: [u8; 4], format| {
            target.upload_texture(TextureUpload {
                extent: Extent {
                    width: 1,
                    height: 1,
                },
                format,
                mips: &[texel.to_vec()],
            })
        };
        let white = upload(&mut target, [255; 4], TextureFormat::Rgba8Unorm)?;
        let detail_texels = [
            ([255, 128, 128, 255], TextureFormat::Rgba8Unorm),
            ([0, 255, 255, 255], TextureFormat::Rgba8Unorm),
            ([160, 0, 0, 255], TextureFormat::Rgba8Srgb),
        ];
        let mut maps = [
            upload(&mut target, detail_texels[0].0, detail_texels[0].1)?,
            upload(&mut target, detail_texels[1].0, detail_texels[1].1)?,
            upload(&mut target, detail_texels[2].0, detail_texels[2].1)?,
        ];
        let vertices = [
            [-3.0, -3.0],
            [-3.0, -3.0],
            [-3.0, -3.0],
            [-1.0, -1.0],
            [3.0, -1.0],
            [-1.0, 3.0],
        ]
        .map(|[x, y]| Vertex {
            clip_position: [x, y, 0.5, 1.0],
            color: [0.2, 0.2, 0.2, 1.0],
            normal_roughness: [0.0, 0.0, 1.0, 1.6],
            view_metallic: [0.0, 0.0, 1.0, 0.0],
            ..Default::default()
        });
        let draw = |target: &mut WgpuOffscreen,
                    texture,
                    material_details: &[MaterialDetailVertex]|
         -> Result<[u8; 4]> {
            let draws = [
                Draw {
                    first_vertex: 0,
                    vertex_count: 3,
                    alpha: zeph_rhi::AlphaMode::Opaque,
                    texture: None,
                },
                Draw {
                    first_vertex: 3,
                    vertex_count: 3,
                    alpha: zeph_rhi::AlphaMode::Opaque,
                    texture: Some(texture),
                },
            ];
            let pixels = target.draw_rgba8(Frame {
                clear: [0.0, 0.0, 0.0, 1.0],
                vertices: &vertices,
                material_details,
                material_uvs: &[],
                draws: &draws,
                lighting: None,
                project_surfaces: &[],
                terrain: None,
                radiance_2d: None,
                visibility: None,
            })?;
            Ok(pixels.as_chunks::<4>().0[8 * extent.width as usize + 8])
        };
        let material =
            |[normal, occlusion, emissive]: [TextureHandle; 3]| DrawTexture::DetailedMaterial {
                base_color: white,
                metallic_roughness: white,
                normal,
                occlusion,
                emissive,
                samplers: Default::default(),
                separate_uvs: false,
            };
        let reference = draw(
            &mut target,
            DrawTexture::Material {
                base_color: white,
                metallic_roughness: white,
                samplers: Default::default(),
                separate_uvs: false,
            },
            &[],
        )?;
        let details = |normal_scale, emissive_occlusion| {
            let mut details = [MaterialDetailVertex::default(); 6];
            details[3..].fill(MaterialDetailVertex {
                tangent: [1.0, 0.0, 0.0, 1.0],
                emissive_occlusion,
                normal_scale,
                ..Default::default()
            });
            details
        };
        let neutral = details(0.0, [0.0; 4]);
        assert_eq!(draw(&mut target, material(maps), &neutral)?, reference);
        let bump = draw(&mut target, material(maps), &details(1.0, [0.0; 4]))?;
        let shaded = draw(
            &mut target,
            material(maps),
            &details(0.0, [0.0, 0.0, 0.0, 1.0]),
        )?;
        let emission = details(0.0, [1.0, 0.0, 0.0, 0.0]);
        let glowing = draw(&mut target, material(maps), &emission)?;
        assert!(bump[0] < reference[0]);
        assert!(shaded[0] < reference[0]);
        assert!(glowing[0] > reference[0]);
        assert_eq!(glowing[1..], reference[1..]);
        println!(
            "Reference {reference:?}, normal {bump:?}, occlusion {shaded:?}, emissive {glowing:?}"
        );

        for (index, (texel, format)) in detail_texels.into_iter().enumerate() {
            let stale = material(maps);
            target.unload_texture(maps[index])?;
            maps[index] = upload(&mut target, texel, format)?;
            assert_ne!(stale, material(maps));
            let error = draw(&mut target, stale, &emission).unwrap_err();
            assert!(
                error.to_string().contains("invalid wgpu texture handle"),
                "{error}"
            );
            assert_eq!(draw(&mut target, material(maps), &emission)?, glowing);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_material_samplers_share_image_and_keep_distinct_filters() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let extent = Extent {
        width: 16,
        height: 16,
    };
    let mut target = WgpuOffscreen::new(extent, true)?;
    println!("{}", target.adapter_name());
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let blue = [0, 0, 255, 255];
    let black = [0, 0, 0, 255];
    let white = [255; 4];
    let mips = [
        [black, red, blue, white].concat(),
        [green, green].concat(),
        black.to_vec(),
    ];
    let image_extent = Extent {
        width: 4,
        height: 1,
    };
    let image = target.upload_texture(TextureUpload {
        extent: image_extent,
        format: TextureFormat::Rgba8Unorm,
        mips: &mips,
    })?;
    let clamp = TextureSampler::default();
    let repeat = TextureSampler {
        address_u: TextureAddressMode::Repeat,
        ..clamp
    };
    let mirror = TextureSampler {
        address_u: TextureAddressMode::MirrorRepeat,
        ..clamp
    };
    let detail = |image, sampler| DrawTexture::DetailedMaterial {
        base_color: image,
        metallic_roughness: image,
        normal: image,
        occlusion: image,
        emissive: image,
        samplers: [repeat, mirror, clamp, repeat, sampler],
        separate_uvs: false,
    };
    let base = |image, sampler| DrawTexture::Material {
        base_color: image,
        metallic_roughness: image,
        samplers: [sampler, clamp],
        separate_uvs: false,
    };
    let sample = |target: &mut WgpuOffscreen, texture, u, slope| -> Result<_> {
        let detailed = matches!(texture, DrawTexture::DetailedMaterial { .. });
        let shade = if detailed { 0.0 } else { 1.0 };
        let vertices = [[-1.0, -1.0], [3.0, -1.0], [-1.0, 3.0]].map(|[x, y]| Vertex {
            clip_position: [x, y, 0.5, 1.0],
            color: [shade, shade, shade, 1.0],
            uv: [u + slope * (x - 1.0 / 16.0), 0.5],
            normal_roughness: [0.0, 0.0, -1.0, 1.6],
            view_metallic: [0.0, 0.0, -1.0, 0.0],
        });
        let details = [MaterialDetailVertex {
            emissive_occlusion: [1.0, 1.0, 1.0, 0.0],
            ..Default::default()
        }; 3];
        let pixels = target.draw_rgba8(Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            material_details: if detailed { &details } else { &[] },
            material_uvs: &[],
            draws: &[Draw {
                first_vertex: 0,
                vertex_count: 3,
                alpha: zeph_rhi::AlphaMode::Opaque,
                texture: Some(texture),
            }],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        })?;
        Ok(pixels.as_chunks::<4>().0[8 * extent.width as usize + 8])
    };

    for (sampler, texel) in [
        (repeat, blue),
        (mirror, red),
        (clamp, white),
        (repeat, blue),
    ] {
        let pixel = sample(&mut target, base(image, sampler), 1.65, 0.0)?;
        assert_eq!(pixel.map(|value| if value >= 96 { 255 } else { 0 }), texel);
        assert_eq!(
            sample(&mut target, detail(image, sampler), 1.65, 0.0)?,
            texel
        );
    }

    let no_mips = TextureSampler {
        min_filter: TextureFilter::Linear,
        mip_filter: TextureMipFilter::None,
        ..clamp
    };
    let nearest_mips = TextureSampler {
        mip_filter: TextureMipFilter::Nearest,
        ..no_mips
    };
    let linear_mips = TextureSampler {
        mip_filter: TextureMipFilter::Linear,
        ..no_mips
    };
    assert_eq!(
        sample(&mut target, detail(image, no_mips), 0.51, 0.0)?,
        blue
    );
    let minification = sample(&mut target, detail(image, no_mips), 0.51, 3.0)?;
    assert!(
        matches!(minification, [175..=185, 0, 190..=200, 255]),
        "{minification:?}"
    );
    assert_eq!(
        sample(&mut target, detail(image, nearest_mips), 0.51, 3.0)?,
        green
    );
    let mixed = sample(&mut target, detail(image, linear_mips), 0.51, 3.0)?;
    assert!(
        matches!(mixed, [110..=130, 195..=210, 120..=140, 255]),
        "{mixed:?}"
    );
    println!("No mip minification: {minification:?}, linear mips: {mixed:?}");

    target.unload_texture(image)?;
    let replacement = target.upload_texture(TextureUpload {
        extent: image_extent,
        format: TextureFormat::Rgba8Unorm,
        mips: &[[black, blue, red, white].concat()],
    })?;
    for stale in [base(image, repeat), detail(image, repeat)] {
        let error = sample(&mut target, stale, 1.65, 0.0).unwrap_err();
        assert!(error.to_string().contains("invalid wgpu texture handle"));
    }
    let pixel = sample(&mut target, base(replacement, repeat), 1.65, 0.0)?;
    assert_eq!(pixel.map(|value| if value >= 96 { 255 } else { 0 }), red);
    assert_eq!(
        sample(&mut target, detail(replacement, repeat), 1.65, 0.0)?,
        red
    );
    Ok(())
}
