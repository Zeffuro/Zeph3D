use anyhow::Result;
use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, Extent, Frame, MaterialDetailVertex, TextureAddressMode,
    TextureFilter, TextureFormat, TextureSampler, TextureUpload, Vertex,
};

use crate::WgpuOffscreen;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_anisotropy_preserves_detail_across_a_narrow_footprint() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut target = WgpuOffscreen::new(
        Extent {
            width: 64,
            height: 64,
        },
        true,
    )?;
    let limit = target.render.max_sampler_anisotropy();
    let mips = (0..=8)
        .map(|level| {
            let size = 256 >> level;
            let stripe_width = 8 >> level;
            (0..size)
                .flat_map(|row| {
                    let value = match stripe_width {
                        0 => 128,
                        width if (row / width) % 2 == 0 => 255,
                        _ => 0,
                    };
                    std::iter::repeat_n([value, value, value, 255], size).flatten()
                })
                .collect()
        })
        .collect::<Vec<Vec<u8>>>();
    let image = target.upload_texture(TextureUpload {
        extent: Extent {
            width: 256,
            height: 256,
        },
        format: TextureFormat::Rgba8Unorm,
        mips: &mips,
    })?;
    let baseline = TextureSampler {
        address_u: TextureAddressMode::Repeat,
        address_v: TextureAddressMode::Repeat,
        ..TextureSampler::trilinear()
    };
    let vertices = [[-1.0, -1.0], [3.0, -1.0], [-1.0, 3.0]].map(|[x, y]| Vertex {
        clip_position: [x, y, 0.5, 1.0],
        color: [1.0, 0.0, 0.0, 1.0],
        uv: [4.0 * (x + 1.0), 0.25 * (y + 1.0)],
        normal_roughness: [0.0, 0.0, -1.0, 1.6],
        view_metallic: [0.0, 0.0, -1.0, 0.0],
    });
    let details = [MaterialDetailVertex {
        emissive_occlusion: [0.0, 1.0, 0.0, 0.0],
        ..Default::default()
    }; 3];
    let capture = |target: &mut WgpuOffscreen, sampler| {
        target.draw_rgba8(Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &vertices,
            material_details: &details,
            material_uvs: &[],
            draws: &[Draw {
                first_vertex: 0,
                vertex_count: 3,
                alpha: AlphaMode::Opaque,
                texture: Some(DrawTexture::DetailedMaterial {
                    base_color: image,
                    metallic_roughness: image,
                    normal: image,
                    occlusion: image,
                    emissive: image,
                    samplers: [sampler, baseline, baseline, baseline, sampler],
                    separate_uvs: false,
                }),
            }],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        })
    };

    let trilinear = capture(&mut target, baseline)?;
    let anisotropic = capture(&mut target, baseline.with_anisotropy(limit))?;
    let over_limit = capture(
        &mut target,
        TextureSampler {
            anisotropy: u16::MAX,
            ..baseline
        },
    )?;
    assert_eq!(anisotropic, over_limit);
    let nearest_mag = TextureSampler {
        mag_filter: TextureFilter::Nearest,
        ..baseline
    };
    assert_eq!(
        capture(&mut target, nearest_mag)?,
        capture(
            &mut target,
            TextureSampler {
                anisotropy: 16,
                ..nearest_mag
            }
        )?
    );
    let contrast = |image: &[u8]| {
        let pixels = image.as_chunks::<4>().0;
        [0, 1].map(|channel| {
            let values = (8..56).map(|row| pixels[row * 64 + 32][channel]);
            values.clone().max().unwrap() - values.min().unwrap()
        })
    };
    let isotropic_contrast = contrast(&trilinear);
    let anisotropic_contrast = contrast(&anisotropic);
    println!(
        "{} ({limit}x), trilinear contrast {isotropic_contrast:?}, anisotropic contrast {anisotropic_contrast:?}",
        target.adapter_name()
    );
    assert!(isotropic_contrast.into_iter().all(|range| range <= 2));
    if limit > 1 {
        assert!(anisotropic_contrast[0] >= 16 && anisotropic_contrast[1] >= 32);
    } else {
        assert_eq!(anisotropic, trilinear);
    }
    Ok(())
}
