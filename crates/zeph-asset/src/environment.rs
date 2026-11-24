use anyhow::{Result, ensure};

use crate::{Asset, AssetKind, Reader};

pub const MAX_ENVIRONMENT_WIDTH: u32 = 512;

#[derive(Clone, Debug, PartialEq)]
pub struct EnvironmentMap {
    width: u32,
    mips: Vec<Vec<u8>>,
    irradiance: Option<[[f32; 3]; 9]>,
}

impl EnvironmentMap {
    pub const SCHEMA_VERSION: u16 = 2;

    pub fn from_mips(width: u32, mips: Vec<Vec<u8>>) -> Result<Self> {
        let sizes = mip_sizes(width)?;
        ensure!(
            mips.len() == sizes.len(),
            "incomplete environment mip chain"
        );
        for (mip, size) in mips.iter().zip(sizes) {
            ensure!(mip.len() == size, "invalid environment mip byte length");
            for &[r0, r1, g0, g1, b0, b1, a0, a1] in mip.as_chunks::<8>().0 {
                ensure!(
                    [[r0, r1], [g0, g1], [b0, b1]]
                        .into_iter()
                        .all(|channel| u16::from_le_bytes(channel) <= 0x7bff)
                        && [a0, a1] == [0x00, 0x3c],
                    "invalid environment radiance"
                );
            }
        }
        Ok(Self {
            width,
            mips,
            irradiance: None,
        })
    }

    pub fn from_filtered_mips(
        width: u32,
        mips: Vec<Vec<u8>>,
        irradiance: [[f32; 3]; 9],
    ) -> Result<Self> {
        ensure!(
            irradiance
                .iter()
                .flatten()
                .all(|&value| value.abs() <= 524032.0),
            "invalid environment irradiance coefficients"
        );
        let mut map = Self::from_mips(width, mips)?;
        map.irradiance = Some(irradiance);
        Ok(map)
    }

    pub fn decode(asset: &Asset<'_>) -> Result<Self> {
        ensure!(
            asset.kind == AssetKind::Environment,
            "asset {} is not an environment",
            asset.id
        );
        ensure!(
            matches!(asset.schema_version, 1 | Self::SCHEMA_VERSION),
            "unsupported environment schema version {}",
            asset.schema_version
        );
        let mut reader = Reader(asset.payload);
        let width = reader.u32()?;
        let sizes = mip_sizes(width)?;
        let filtered = asset.schema_version == Self::SCHEMA_VERSION;
        let irradiance_bytes = if filtered {
            size_of::<[[f32; 3]; 9]>()
        } else {
            0
        };
        ensure!(
            reader.0.len() == sizes.clone().sum::<usize>() + irradiance_bytes,
            "invalid environment payload length"
        );
        let mips = sizes
            .map(|size| reader.take(size).map(<[u8]>::to_vec))
            .collect::<Result<_>>()?;
        if filtered {
            let mut irradiance = [[0.0; 3]; 9];
            for coefficient in &mut irradiance {
                *coefficient = reader.floats()?;
            }
            Self::from_filtered_mips(width, mips, irradiance)
        } else {
            Self::from_mips(width, mips)
        }
    }

    pub fn dimensions(&self) -> [u32; 2] {
        [self.width, self.width / 2]
    }

    /// Full mip chain of little-endian linear RGBA16F texels.
    pub fn mips(&self) -> &[Vec<u8>] {
        &self.mips
    }

    /// Coefficients of normalized irradiance for 1, x, y, z, xy, yz, xz, 3y²−1, x²−z².
    pub fn irradiance(&self) -> Option<&[[f32; 3]; 9]> {
        self.irradiance.as_ref()
    }

    pub fn payload(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(
            4 + self.mips.iter().map(Vec::len).sum::<usize>()
                + self.irradiance.as_ref().map_or(0, std::mem::size_of_val),
        );
        bytes.extend(self.width.to_le_bytes());
        for mip in &self.mips {
            bytes.extend(mip);
        }
        if let Some(coefficients) = self.irradiance {
            bytes.extend(
                coefficients
                    .into_iter()
                    .flatten()
                    .flat_map(f32::to_le_bytes),
            );
        }
        bytes
    }
}

fn mip_sizes(width: u32) -> Result<impl ExactSizeIterator<Item = usize> + Clone> {
    ensure!(
        (2..=MAX_ENVIRONMENT_WIDTH).contains(&width) && width.is_power_of_two(),
        "invalid environment width {width}"
    );
    let mips = (width.ilog2() + 1) as usize;
    Ok((0..mips).map(move |level| {
        let w = width >> level;
        let h = (w / 2).max(1);
        (w * h * 8) as usize
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AssetId, encode};

    #[test]
    fn refuses_incomplete_and_invalid_half_float_payloads() -> Result<()> {
        let id = AssetId::parse("environment/test")?;
        let mips = [16, 8].map(|size| [0, 0, 0, 0, 0, 0, 0, 0x3c].repeat(size / 8));
        let sky = EnvironmentMap::from_mips(2, mips.to_vec())?;
        let payload = sky.payload();
        let decode = |payload: &[u8]| {
            let bytes = encode(&id, AssetKind::Environment, 1, &[], payload)?;
            EnvironmentMap::decode(&Asset::decode(&bytes)?)
        };
        assert_eq!(decode(&payload)?, sky);
        assert!(decode(&payload[..payload.len() - 1]).is_err());
        let mut invalid = payload;
        invalid[4..6].copy_from_slice(&0x7e00_u16.to_le_bytes());
        assert!(decode(&invalid).is_err());
        invalid[4..6].copy_from_slice(&0x8001_u16.to_le_bytes());
        assert!(decode(&invalid).is_err());
        invalid[4..6].fill(0);
        invalid[11] = 0;
        assert!(decode(&invalid).is_err());
        Ok(())
    }

    #[test]
    fn filtered_schema_round_trips_signed_irradiance_and_checks_its_tail() -> Result<()> {
        let id = AssetId::parse("environment/filtered")?;
        let mips = [16, 8].map(|size| [0, 0, 0, 0, 0, 0, 0, 0x3c].repeat(size / 8));
        let mut coefficients = [[0.0; 3]; 9];
        coefficients[0] = [2.0, 0.25, 4.0];
        coefficients[8] = [-0.5, 0.0, 0.13];
        let map = EnvironmentMap::from_filtered_mips(2, mips.to_vec(), coefficients)?;
        let decode = |payload: &[u8], version| {
            let bytes = encode(&id, AssetKind::Environment, version, &[], payload)?;
            EnvironmentMap::decode(&Asset::decode(&bytes)?)
        };
        let mut payload = map.payload();
        assert_eq!(decode(&payload, 2)?.irradiance(), Some(&coefficients));
        assert_eq!(decode(&payload, 2)?, map);
        assert!(decode(&payload, 1).is_err());
        assert!(decode(&payload[..payload.len() - 4], 2).is_err());
        let tail = payload.len() - 4;
        payload[tail..].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(decode(&payload, 2).is_err());
        Ok(())
    }
}
