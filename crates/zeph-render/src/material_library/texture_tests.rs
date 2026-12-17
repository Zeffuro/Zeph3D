use anyhow::Result;
use zeph_asset::{Asset, Texture};
use zeph_rhi::TextureFormat;

use super::PreparedTexture;

#[test]
fn mip_layout_matches_prepared_texture() -> Result<()> {
    let asset = Asset::decode(include_bytes!(
        "../../../../projects/showcase/assets/texture/checker.zasset"
    ))?;
    let raw_fixtures: &[&[u8]] = &[
        include_bytes!("../../../../projects/showcase/source/landing-stencil.ktx2"),
        include_bytes!("../../../zeph-asset/tests/fixtures/checker-etc1s.ktx2"),
        include_bytes!("../../../zeph-asset/tests/fixtures/odd-rgba.ktx2"),
        include_bytes!("../../../zeph-asset/tests/fixtures/odd-uastc.ktx2"),
        include_bytes!("../../../zeph-asset/tests/fixtures/odd-rgba-zstd.ktx2"),
        include_bytes!("../../../zeph-asset/tests/fixtures/odd-uastc-zstd.ktx2"),
    ];
    let mut textures = vec![Texture::decode(&asset)?];
    for fixture in raw_fixtures {
        textures.push(Texture::from_ktx2(fixture.to_vec())?);
    }

    for texture in textures {
        let expected_bc7 = if texture.srgb() {
            TextureFormat::Bc7Srgb
        } else {
            TextureFormat::Bc7Unorm
        };
        for (force_rgba8, supports_bc7) in [(false, true), (false, false), (true, true)] {
            let supports = |format| {
                assert!(!force_rgba8);
                assert_eq!(format, expected_bc7);
                supports_bc7
            };
            for level in 0..texture.mip_count() {
                let planned = PreparedTexture::mip_layout(&texture, level, force_rgba8, supports);
                let prepared = PreparedTexture::from_mip(&texture, level, force_rgba8, supports)?;
                let upload = prepared.upload();
                upload.validate()?;
                let bytes = upload.mips.iter().map(|mip| mip.len() as u64).sum();
                assert_eq!(planned, Some((upload.format, bytes)));
            }
        }
        assert_eq!(
            PreparedTexture::mip_layout(&texture, texture.mip_count(), false, |_| true),
            None
        );
    }
    Ok(())
}

fn showcase(bytes: &[u8]) -> Result<Texture> {
    Texture::decode(&Asset::decode(bytes)?)
}

#[test]
fn compact_layout_matches_each_mip_suffix_and_preserves_opaque_bc1() -> Result<()> {
    use TextureFormat::{Bc1Srgb, Bc4Unorm, Bc5Unorm, Rgba8Srgb, Rgba8Unorm};

    let checker = showcase(include_bytes!(
        "../../../../projects/showcase/assets/texture/checker.zasset"
    ))?;
    let etc1s = Texture::from_ktx2(
        include_bytes!("../../../zeph-asset/tests/fixtures/checker-etc1s.ktx2").to_vec(),
    )?;
    let normal = showcase(include_bytes!(
        "../../../../projects/showcase/assets/texture/swatch-normal.zasset"
    ))?;
    let occlusion = showcase(include_bytes!(
        "../../../../projects/showcase/assets/texture/swatch-occlusion.zasset"
    ))?;
    for (texture, preferred, bytes) in [
        (checker, Bc1Srgb, 10936),
        (etc1s, Bc1Srgb, 10936),
        (normal, Bc5Unorm, 5488),
        (occlusion, Bc4Unorm, 2744),
    ] {
        let full =
            PreparedTexture::compact_from_mip(&texture, 0, preferred, |_| true)?.into_upload();
        assert_eq!(full.format, preferred);
        assert_eq!(full.mips.iter().map(Vec::len).sum::<usize>(), bytes);
        if preferred == Bc1Srgb {
            for block in full.mips.iter().flat_map(|mip| mip.as_chunks::<8>().0) {
                let a = u16::from_le_bytes(block[..2].try_into()?);
                let b = u16::from_le_bytes(block[2..4].try_into()?);
                if a <= b {
                    let bits = u32::from_le_bytes(block[4..].try_into()?);
                    assert!((0..16).all(|i| (bits >> (2 * i)) & 3 != 3));
                }
            }
        }
        for level in 0..texture.mip_count() {
            let prepared = PreparedTexture::compact_from_mip(&texture, level, preferred, |_| true)?;
            let upload = prepared.upload();
            upload.validate()?;
            let bytes = upload.mips.iter().map(|mip| mip.len() as u64).sum();
            assert_eq!(
                PreparedTexture::compact_mip_layout(&texture, level, preferred, |_| true),
                Some((upload.format, bytes))
            );
            if level + 2 < texture.mip_count() {
                assert_eq!(upload.format, preferred);
                assert_eq!(upload.mips, &full.mips[level as usize..]);
            } else {
                assert_eq!(
                    upload.format,
                    if texture.srgb() {
                        Rgba8Srgb
                    } else {
                        Rgba8Unorm
                    }
                );
            }
        }
        assert!(
            PreparedTexture::compact_from_mip(&texture, u32::MAX, preferred, |_| true).is_err()
        );
        assert_eq!(
            PreparedTexture::compact_mip_layout(&texture, u32::MAX, preferred, |_| true),
            None
        );
    }
    Ok(())
}

#[test]
fn incompatible_or_unavailable_compact_formats_keep_standard_uploads() -> Result<()> {
    use TextureFormat::{Bc1Srgb, Bc4Unorm, Bc5Unorm, Bc7Srgb, Bc7Unorm, Rgba8Srgb, Rgba8Unorm};

    let checker = showcase(include_bytes!(
        "../../../../projects/showcase/assets/texture/checker.zasset"
    ))?;
    let normal = showcase(include_bytes!(
        "../../../../projects/showcase/assets/texture/swatch-normal.zasset"
    ))?;
    let raw = Texture::from_ktx2(
        include_bytes!("../../../../projects/showcase/source/landing-stencil.ktx2").to_vec(),
    )?;
    let odd = Texture::from_ktx2(
        include_bytes!("../../../zeph-asset/tests/fixtures/odd-rgba-zstd.ktx2").to_vec(),
    )?;
    for (texture, preferred, support_all, expected) in [
        (&checker, Bc4Unorm, true, Bc7Srgb),
        (&checker, Bc5Unorm, true, Bc7Srgb),
        (&normal, Bc1Srgb, true, Bc7Unorm),
        (&raw, Bc1Srgb, true, Rgba8Srgb),
        (&odd, Bc5Unorm, true, Rgba8Unorm),
        (&checker, Bc1Srgb, false, Bc7Srgb),
        (&normal, Bc5Unorm, false, Bc7Unorm),
        (&normal, Bc4Unorm, false, Rgba8Unorm),
    ] {
        let supports = |format| support_all || format == expected;
        let default = PreparedTexture::new(texture, false, supports)?;
        let compact = PreparedTexture::compact_from_mip(texture, 0, preferred, supports)?;
        assert_eq!(compact.upload().format, expected);
        assert_eq!(compact.upload().mips, default.upload().mips);
        assert_eq!(
            PreparedTexture::compact_mip_layout(texture, 0, preferred, supports),
            PreparedTexture::mip_layout(texture, 0, false, supports)
        );
    }
    Ok(())
}
