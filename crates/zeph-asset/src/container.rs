use std::io::Read;

use anyhow::{Context, Result, bail, ensure};

use crate::{AssetId, ContentHash, MAX_FILE_BYTES, Reader};

const MAGIC: [u8; 8] = *b"ZEPHASST";
const CONTAINER_VERSION: u16 = 1;
const ENDIAN_MARKER: u32 = 0x0102_0304;
const HEADER_BYTES: usize = 56;
const MAX_DEPENDENCIES: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub enum AssetKind {
    Mesh = 1,
    Texture = 2,
    Animation = 3,
    Environment = 4,
    Font = 5,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[repr(u16)]
pub enum DependencyKind {
    Source = 1,
    Asset = 2,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Dependency {
    pub kind: DependencyKind,
    pub id: AssetId,
    pub hash: ContentHash,
}

pub struct Asset<'a> {
    pub id: AssetId,
    pub kind: AssetKind,
    pub schema_version: u16,
    pub hash: ContentHash,
    pub dependencies: Vec<Dependency>,
    pub payload: &'a [u8],
}

pub fn encode(
    id: &AssetId,
    kind: AssetKind,
    schema_version: u16,
    dependencies: &[Dependency],
    payload: &[u8],
) -> Result<Vec<u8>> {
    ensure!(schema_version != 0, "asset schema version must be positive");
    ensure!(
        dependencies.len() <= MAX_DEPENDENCIES,
        "too many asset dependencies"
    );
    let mut order: Vec<_> = dependencies.iter().collect();
    order.sort_unstable_by(|a, b| key(a).cmp(&key(b)));
    ensure!(
        order.windows(2).all(|pair| key(pair[0]) < key(pair[1])),
        "duplicate asset dependency"
    );
    let dependency_bytes: usize = order
        .iter()
        .map(|dependency| 36 + dependency.id.as_str().len())
        .sum();
    let total = HEADER_BYTES + 2 + id.as_str().len() + 2 + dependency_bytes;
    ensure!(
        payload.len() <= MAX_FILE_BYTES - total,
        "asset payload exceeds the size limit"
    );
    let mut bytes = Vec::with_capacity(total + payload.len());
    bytes.extend(MAGIC);
    bytes.extend(CONTAINER_VERSION.to_le_bytes());
    bytes.extend((kind as u16).to_le_bytes());
    bytes.extend(schema_version.to_le_bytes());
    bytes.extend(0_u16.to_le_bytes());
    bytes.extend(ENDIAN_MARKER.to_le_bytes());
    bytes.extend(((total + payload.len() - HEADER_BYTES) as u32).to_le_bytes());
    bytes.extend([0; 32]);
    write_id(&mut bytes, id);
    bytes.extend((order.len() as u16).to_le_bytes());
    for dependency in order {
        bytes.extend((dependency.kind as u16).to_le_bytes());
        write_id(&mut bytes, &dependency.id);
        bytes.extend(dependency.hash);
    }
    bytes.extend(payload);
    let hash = container_hash(&bytes);
    bytes[24..HEADER_BYTES].copy_from_slice(&hash);
    Ok(bytes)
}

impl<'a> Asset<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self> {
        let mut input = Reader(bytes);
        let (kind, schema_version, hash) = read_header(&mut input, bytes.len() as u64)?;
        ensure!(hash == container_hash(bytes), "asset content hash mismatch");
        let id = read_id(&mut input)?;
        let count = usize::from(input.u16()?);
        ensure!(count <= MAX_DEPENDENCIES, "too many asset dependencies");
        let mut dependencies = Vec::with_capacity(count);
        for _ in 0..count {
            let kind = match input.u16()? {
                1 => DependencyKind::Source,
                2 => DependencyKind::Asset,
                other => bail!("unknown dependency kind {other}"),
            };
            let dependency = Dependency {
                kind,
                id: read_id(&mut input)?,
                hash: input.array()?,
            };
            ensure!(
                dependencies
                    .last()
                    .is_none_or(|last| key(last) < key(&dependency)),
                "asset dependencies must be unique and sorted"
            );
            dependencies.push(dependency);
        }
        Ok(Self {
            id,
            kind,
            schema_version,
            hash,
            dependencies,
            payload: input.0,
        })
    }

    pub fn dependencies_match(&self, current: &[Dependency]) -> bool {
        self.dependencies.len() == current.len()
            && self
                .dependencies
                .iter()
                .all(|known| current.contains(known))
    }

    /// Reads the declared ID from the header. Payload integrity still requires decoding.
    pub fn read_id(input: impl Read, file_bytes: u64) -> Result<AssetId> {
        Self::read_identity(input, file_bytes).map(|(id, _)| id)
    }

    pub(crate) fn read_identity(
        mut input: impl Read,
        file_bytes: u64,
    ) -> Result<(AssetId, AssetKind)> {
        let mut header = [0; HEADER_BYTES + 2];
        input.read_exact(&mut header)?;
        let mut fields = Reader(&header);
        let (kind, _, _) = read_header(&mut fields, file_bytes)?;
        let length = usize::from(fields.u16()?);
        let mut id = [0; 255];
        let id = id.get_mut(..length).context("asset ID exceeds 255 bytes")?;
        input.read_exact(id)?;
        Ok((AssetId::parse(std::str::from_utf8(id)?)?, kind))
    }
}

fn read_header(input: &mut Reader<'_>, file_bytes: u64) -> Result<(AssetKind, u16, ContentHash)> {
    ensure!(
        file_bytes <= MAX_FILE_BYTES as u64,
        "asset exceeds the size limit"
    );
    ensure!(input.array::<8>()? == MAGIC, "invalid Zeph asset magic");
    let version = input.u16()?;
    ensure!(
        version == CONTAINER_VERSION,
        "unsupported asset container version {version}"
    );
    let kind = match input.u16()? {
        1 => AssetKind::Mesh,
        2 => AssetKind::Texture,
        3 => AssetKind::Animation,
        4 => AssetKind::Environment,
        5 => AssetKind::Font,
        other => bail!("unknown asset kind {other}"),
    };
    let schema_version = input.u16()?;
    ensure!(schema_version != 0, "invalid asset schema version");
    ensure!(input.u16()? == 0, "unsupported asset container flags");
    ensure!(input.u32()? == ENDIAN_MARKER, "invalid asset endian marker");
    let body_bytes = input.u32()? as u64;
    let hash = input.array()?;
    ensure!(
        file_bytes == HEADER_BYTES as u64 + body_bytes,
        "asset container length mismatch"
    );
    Ok((kind, schema_version, hash))
}

fn key(dependency: &Dependency) -> (DependencyKind, &AssetId) {
    (dependency.kind, &dependency.id)
}

fn container_hash(bytes: &[u8]) -> ContentHash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&bytes[..24]);
    hasher.update(&bytes[HEADER_BYTES..]);
    *hasher.finalize().as_bytes()
}

pub(crate) fn write_id(bytes: &mut Vec<u8>, id: &AssetId) {
    bytes.extend((id.as_str().len() as u16).to_le_bytes());
    bytes.extend(id.as_str().as_bytes());
}

pub(crate) fn read_id(input: &mut Reader<'_>) -> Result<AssetId> {
    let len = usize::from(input.u16()?);
    let id = std::str::from_utf8(input.take(len)?).context("invalid UTF-8 in asset ID")?;
    AssetId::parse(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_bytes_reject_corruption_and_invalidate_dependencies() -> Result<()> {
        let id = AssetId::parse("mesh/test")?;
        let dependencies = [
            Dependency {
                kind: DependencyKind::Asset,
                id: AssetId::parse("texture/grid")?,
                hash: [1; 32],
            },
            Dependency {
                kind: DependencyKind::Source,
                id: AssetId::parse("source/test")?,
                hash: [2; 32],
            },
        ];
        let mut data = encode(&id, AssetKind::Mesh, 1, &dependencies, b"sample")?;
        let reversed = [dependencies[1].clone(), dependencies[0].clone()];
        assert_eq!(data, encode(&id, AssetKind::Mesh, 1, &reversed, b"sample")?);
        let asset = Asset::decode(&data)?;
        assert!(asset.dependencies_match(&dependencies));
        let mut updated = dependencies;
        updated[1].hash = [3; 32];
        assert!(!asset.dependencies_match(&updated));
        assert_ne!(data, encode(&id, AssetKind::Mesh, 1, &updated, b"sample")?);
        assert!(Asset::decode(&data[..data.len() - 1]).is_err());
        *data.last_mut().unwrap() ^= 1;
        assert!(Asset::decode(&data).is_err());
        Ok(())
    }

    #[test]
    fn rejects_version_and_ambiguous_paths() -> Result<()> {
        let id = AssetId::parse("mesh/test")?;
        let mut data = encode(&id, AssetKind::Mesh, 1, &[], &[])?;
        data[8] = 2;
        assert!(Asset::decode(&data).is_err());
        for path in [
            "../test",
            "/mesh",
            "mesh\\test",
            "mesh//test",
            "mesh/Com1",
            "mesh/com1",
            "mesh/con",
            "mesh/",
        ] {
            assert!(AssetId::parse(path).is_err());
        }
        Ok(())
    }
}
