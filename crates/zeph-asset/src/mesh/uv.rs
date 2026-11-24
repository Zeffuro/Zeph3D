use anyhow::{Context, Result, ensure};

use crate::{ImportedMaterial, Reader};

#[derive(Debug, PartialEq)]
pub struct MeshUvSets {
    pub bindings: [u8; 5],
    pub additional: Vec<Vec<[f32; 2]>>,
}

impl MeshUvSets {
    pub fn coordinate(&self, primary: [f32; 2], vertex: usize, role: usize) -> [f32; 2] {
        match self.bindings[role] {
            0 => primary,
            channel => self.additional[usize::from(channel) - 1][vertex],
        }
    }

    pub(crate) fn validate(&self, vertices: usize) -> Result<()> {
        let count = self.additional.len();
        ensure!(
            (1..=4).contains(&count)
                && self.bindings[0] == 0
                && self
                    .bindings
                    .iter()
                    .all(|&channel| usize::from(channel) <= count)
                && (1..=count as u8).all(|channel| self.bindings.contains(&channel)),
            "invalid mesh UV set bindings"
        );
        for channel in &self.additional {
            ensure!(
                channel.len() == vertices,
                "mesh UV set must match the vertex count"
            );
            ensure!(
                channel.iter().flatten().all(|value| value.is_finite()),
                "non-finite mesh UV coordinate"
            );
        }
        Ok(())
    }

    pub(crate) fn validate_roles(&self, material: Option<&ImportedMaterial>) -> Result<()> {
        let material = material.context("separate UV sets require an imported material")?;
        ensure!(
            material
                .texture_roles()
                .into_iter()
                .zip(self.bindings)
                .all(|((_, map, _), channel)| channel == 0 || map.is_some()),
            "separate UV channel requires a texture binding"
        );
        Ok(())
    }

    pub(crate) fn encoded_bytes(&self) -> usize {
        self.bindings.len()
            + self
                .additional
                .iter()
                .map(|channel| channel.len() * 8)
                .sum::<usize>()
    }

    pub(crate) fn write(&self, bytes: &mut Vec<u8>) {
        bytes.push(self.additional.len() as u8);
        bytes.extend(self.bindings);
        for channel in &self.additional {
            for uv in channel {
                super::write_floats(bytes, *uv);
            }
        }
    }

    pub(crate) fn read(data: &mut Reader<'_>, vertices: usize) -> Result<Option<Self>> {
        let count = data.take(1)?[0];
        if count == 0 {
            return Ok(None);
        }
        ensure!(count <= 4, "too many additional mesh UV sets");
        let bindings = data.take(5)?.try_into().expect("five texture bindings");
        let bytes = vertices
            .checked_mul(usize::from(count) * 8)
            .context("mesh UV set size overflow")?;
        let mut coordinates = Reader(data.take(bytes)?);
        let mut additional = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            additional.push(
                (0..vertices)
                    .map(|_| coordinates.floats())
                    .collect::<Result<_>>()?,
            );
        }
        Ok(Some(Self {
            bindings,
            additional,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auxiliary_coordinates_reject_missing_channels_and_invalid_samples() -> Result<()> {
        let mut sets = MeshUvSets {
            bindings: [0, 0, 1, 0, 0],
            additional: vec![vec![[1.5, -0.5], [0.0, 1.0]]],
        };
        sets.validate(2)?;
        let mut bytes = Vec::new();
        sets.write(&mut bytes);
        assert_eq!(
            MeshUvSets::read(&mut Reader(&bytes), 2)?.as_ref(),
            Some(&sets)
        );
        assert!(MeshUvSets::read(&mut Reader(&bytes[..bytes.len() - 1]), 2).is_err());
        sets.bindings[2] = 2;
        assert!(sets.validate(2).is_err());
        sets.bindings[2] = 1;
        sets.additional[0][0][0] = f32::NAN;
        assert!(sets.validate(2).is_err());
        Ok(())
    }
}
