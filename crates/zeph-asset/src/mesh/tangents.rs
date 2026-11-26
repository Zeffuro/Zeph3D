use anyhow::{Result, bail, ensure};
use glam::Vec3;

use super::{MeshPrimitive, Reader, write_floats};

const TANGENT_BYTES: usize = size_of::<[f32; 4]>();
const UNIT_LENGTH_TOLERANCE: f32 = 1e-3;

pub(super) fn validate(
    primitives: &[MeshPrimitive],
    channels: &[Option<Vec<[f32; 4]>>],
) -> Result<()> {
    ensure!(
        channels.len() == primitives.len(),
        "mesh tangent table must match the primitive count"
    );
    ensure!(
        channels.iter().any(Option::is_some),
        "mesh tangent table must contain at least one channel"
    );
    for (primitive, channel) in primitives.iter().zip(channels) {
        let Some(channel) = channel else { continue };
        ensure!(
            channel.len() == primitive.vertices.len(),
            "mesh tangent channel must match the vertex count"
        );
        for &[x, y, z, w] in channel {
            ensure!(
                (Vec3::new(x, y, z).length() - 1.0).abs() <= UNIT_LENGTH_TOLERANCE,
                "mesh tangent direction must be finite and normalized"
            );
            ensure!(
                w == -1.0 || w == 1.0,
                "mesh tangent handedness must be -1 or 1"
            );
        }
    }
    Ok(())
}

pub(super) fn encoded_bytes(channels: &[Option<Vec<[f32; 4]>>]) -> usize {
    if channels.is_empty() {
        return 0;
    }
    size_of::<u16>()
        + channels.len()
        + channels
            .iter()
            .flatten()
            .map(|channel| channel.len() * TANGENT_BYTES)
            .sum::<usize>()
}

pub(super) fn write(channels: &[Option<Vec<[f32; 4]>>], bytes: &mut Vec<u8>) {
    for channel in channels {
        bytes.push(u8::from(channel.is_some()));
        if let Some(channel) = channel {
            for tangent in channel {
                write_floats(bytes, *tangent);
            }
        }
    }
}

pub(super) fn read(
    primitives: &[MeshPrimitive],
    data: &mut Reader<'_>,
) -> Result<Vec<Option<Vec<[f32; 4]>>>> {
    primitives
        .iter()
        .map(|primitive| match data.take(1)?[0] {
            0 => Ok(None),
            1 => {
                let count = primitive.vertices.len();
                let mut input = Reader(data.take(count * TANGENT_BYTES)?);
                let channel = (0..count).map(|_| input.floats()).collect::<Result<_>>()?;
                Ok(Some(channel))
            }
            _ => bail!("invalid mesh tangent channel flag"),
        })
        .collect()
}
