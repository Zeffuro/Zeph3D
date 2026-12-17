use std::{
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use tempfile::NamedTempFile;
use zeph_asset::{Texture, content_hash};
use zeph_render::PreparedTexture;
use zeph_rhi::{Extent, OwnedTextureUpload, TextureFormat};

const STORAGE_LIMIT: u64 = 1024 * 1024 * 1024;

fn directory() -> Option<PathBuf> {
    let path = if let Some(value) = env::var_os("ZEPH_TEXTURE_CACHE") {
        PathBuf::from(value)
    } else if cfg!(windows) {
        PathBuf::from(env::var_os("LOCALAPPDATA")?).join("zeph3d/Cache")
    } else {
        env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")))?
            .join("zeph3d")
    };
    path.is_absolute().then(|| path.join("blocks-v1"))
}

struct Entry {
    path: PathBuf,
    key: [u8; 32],
    extent: Extent,
    levels: u32,
    format: TextureFormat,
    bytes: u64,
}

impl Entry {
    fn new(root: &Path, texture: &Texture, first: u32, format: TextureFormat, bytes: u64) -> Self {
        let [width, height] = texture.dimensions();
        let mut input = content_hash(texture.ktx2()).to_vec();
        input.extend_from_slice(&first.to_le_bytes());
        input.extend_from_slice(format!("{format:?}").as_bytes());
        let key = content_hash(&input);
        use std::fmt::Write as _;
        let mut name = String::with_capacity(64);
        for b in key {
            write!(&mut name, "{b:02x}").unwrap();
        }
        Self {
            path: root.join(format!("{name}.blocks")),
            key,
            extent: Extent {
                width: (width >> first).max(1),
                height: (height >> first).max(1),
            },
            levels: texture.mip_count() - first,
            format,
            bytes,
        }
    }

    fn length(&self) -> u64 {
        32 + self.bytes + 32 * u64::from(self.levels)
    }

    fn read(&self) -> Result<OwnedTextureUpload> {
        let meta = self.path.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.len() == self.length(),
            "invalid cached block size"
        );
        let mut file = File::open(&self.path)?;
        let mut digest = [0; 32];
        file.read_exact(&mut digest)?;
        ensure!(digest == self.key, "wrong block cache key");
        let mut mips = Vec::new();
        let block = self.format.block_extent();
        for level in 0..self.levels {
            let count = |n: u32| (n >> level).max(1).div_ceil(block) as usize;
            let mut mip = vec![
                0;
                count(self.extent.width)
                    * count(self.extent.height)
                    * self.format.block_size() as usize
            ];
            file.read_exact(&mut digest)?;
            file.read_exact(&mut mip)?;
            ensure!(digest == content_hash(&mip), "bad mip checksum");
            mips.push(mip);
        }
        let upload = OwnedTextureUpload {
            extent: self.extent,
            format: self.format,
            mips,
        };
        upload.as_upload().validate()?;
        Ok(upload)
    }

    fn store(&self, upload: &OwnedTextureUpload) -> io::Result<()> {
        let root = self.path.parent().unwrap();
        fs::create_dir_all(root)?;
        let Some(mut admission) = Admission::begin(root, &self.path, self.length())? else {
            return Ok(());
        };
        let mut temp = NamedTempFile::new_in(root)?;
        temp.write_all(&self.key)?;
        for mip in &upload.mips {
            temp.write_all(&content_hash(mip))?;
            temp.write_all(mip)?;
        }
        temp.persist(&self.path)?;
        admission.commit();
        Ok(())
    }
}

type Usage = Option<(PathBuf, u64, u64)>;

struct Admission {
    _lock: File,
    usage: std::sync::MutexGuard<'static, Usage>,
    next: Usage,
}

impl Admission {
    fn begin(root: &Path, path: &Path, bytes: u64) -> io::Result<Option<Self>> {
        use std::{
            io::{Seek, SeekFrom},
            sync::Mutex,
        };
        static LAST: Mutex<Usage> = Mutex::new(None);
        let mut guard = LAST.lock().unwrap();
        let mut lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("generation"))?;
        if lock.try_lock().is_err() {
            return Ok(None);
        }
        let mut buf = [0; 8];
        let valid = lock.read_exact(&mut buf).is_ok();
        let generation = u64::from_le_bytes(buf);
        let total = if let Some((folder, stamp, total)) = guard.as_ref()
            && valid
            && folder == root
            && *stamp == generation
        {
            *total
        } else {
            let mut total = 0u64;
            for item in fs::read_dir(root)? {
                let item = item?;
                if item.path().extension().is_some_and(|ext| ext == "blocks") {
                    total = total.saturating_add(item.metadata()?.len());
                }
            }
            *guard = Some((root.to_owned(), generation, total));
            total
        };
        let replaced = match path.symlink_metadata() {
            Ok(meta) if meta.is_file() => meta.len(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => 0,
            _ => return Ok(None),
        };
        let next = total.saturating_sub(replaced).saturating_add(bytes);
        if next > STORAGE_LIMIT {
            return Ok(None);
        }
        // Advance before publishing so another process recounts even after an interrupted write.
        let stamp = generation.wrapping_add(1);
        lock.seek(SeekFrom::Start(0))?;
        lock.write_all(&stamp.to_le_bytes())?;
        Ok(Some(Self {
            _lock: lock,
            usage: guard,
            next: Some((root.to_owned(), stamp, next)),
        }))
    }

    fn commit(&mut self) {
        *self.usage = self.next.take();
    }
}

pub(super) fn layout(
    texture: &Texture,
    first: u32,
    preferred: Option<TextureFormat>,
    force_rgba8: bool,
    supports: impl Fn(TextureFormat) -> bool,
) -> Option<(TextureFormat, u64)> {
    if !force_rgba8 && let Some(format) = preferred {
        return PreparedTexture::compact_mip_layout(texture, first, format, supports);
    }
    PreparedTexture::mip_layout(texture, first, force_rgba8, supports)
}

pub(super) fn prepare(
    texture: &Texture,
    first: u32,
    format: TextureFormat,
    bytes: u64,
) -> Result<OwnedTextureUpload> {
    let entry = if format.block_extent() > 1 && bytes >= 4096 {
        directory().map(|root| Entry::new(&root, texture, first, format, bytes))
    } else {
        None
    };
    if let Some(entry) = &entry
        && let Ok(upload) = entry.read()
    {
        println!("Texture block cache hit ({format:?}, {bytes} bytes)");
        return Ok(upload);
    }
    let supports = |candidate| candidate == format;
    let prepared = match format {
        TextureFormat::Bc1Srgb | TextureFormat::Bc4Unorm | TextureFormat::Bc5Unorm => {
            PreparedTexture::compact_from_mip(texture, first, format, supports)?
        }
        _ => PreparedTexture::from_mip(texture, first, false, supports)?,
    };
    let upload = prepared.into_upload();
    ensure!(
        upload.format == format && upload.mips.iter().map(|m| m.len() as u64).sum::<u64>() == bytes,
        "texture upload differs from prediction"
    );
    if let Some(entry) = entry {
        let _ = entry.store(&upload);
    }
    Ok(upload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_cache_validates_keys_sizes_and_each_mip_before_use() -> Result<()> {
        let t = Texture::from_ktx2(
            include_bytes!("../../../../crates/zeph-asset/tests/fixtures/checker-etc1s.ktx2")
                .to_vec(),
        )?;
        let root = tempfile::tempdir()?;
        let (fmt, n) = layout(&t, 0, None, false, |_| true).unwrap();
        assert_eq!(fmt.block_extent(), 4);
        let entry = Entry::new(root.path(), &t, 0, fmt, n);
        assert!(entry.read().is_err());
        let cooked = PreparedTexture::new(&t, false, |_| true)?.into_upload();
        entry.store(&cooked)?;
        assert_eq!(entry.read()?.mips, cooked.mips);
        assert_ne!(entry.key, Entry::new(root.path(), &t, 1, fmt, n).key);
        assert_ne!(
            entry.key,
            Entry::new(root.path(), &t, 0, TextureFormat::Bc1Srgb, n).key
        );
        let bytes = fs::read(&entry.path)?;
        for index in [0, 32, 64, bytes.len() - 1] {
            let mut corrupted = bytes.clone();
            corrupted[index] ^= 1;
            fs::write(&entry.path, &corrupted)?;
            assert!(entry.read().is_err());
        }
        fs::write(&entry.path, &bytes[..bytes.len() - 1])?;
        assert!(entry.read().is_err());
        entry.store(&cooked)?;
        assert_eq!(entry.read()?.mips, cooked.mips);
        let (forced, _) = layout(&t, 0, Some(TextureFormat::Bc1Srgb), true, |_| true).unwrap();
        assert_eq!(forced.block_extent(), 1);
        Ok(())
    }
}
