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
