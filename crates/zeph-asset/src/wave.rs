use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

use crate::{AssetId, RuntimeAssetDir};

const PCM_MONO_48KHZ: [u8; 16] = [1, 0, 1, 0, 0x80, 0xbb, 0, 0, 0, 0x77, 1, 0, 2, 0, 16, 0];
const MAX_CUE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CUE_SECONDS: u64 = 2;

pub fn load_audio_path(project: &Path, id: &AssetId) -> Result<PathBuf> {
    RuntimeAssetDir::open(&project.join("assets"))?.load_audio_path(id)
}

impl RuntimeAssetDir {
    pub fn load_audio_path(&self, id: &AssetId) -> Result<PathBuf> {
        id.audio_relative_path()?;
        let path = self.require(id)?;
        open_wave(&path)?;
        Ok(path)
    }

    pub fn load_audio_cue_path(&self, id: &AssetId) -> Result<PathBuf> {
        id.audio_relative_path()?;
        let path = self.require(id)?;
        open_cue_wave(&path)?;
        Ok(path)
    }
}

pub fn open_wave(path: &Path) -> Result<(File, u64)> {
    open_wave_for(path, false)
}

pub fn open_cue_wave(path: &Path) -> Result<(File, u64)> {
    open_wave_for(path, true)
}

pub fn read_cue_wave(path: &Path) -> Result<Vec<u8>> {
    let (wave, size) = open_cue_wave(path)?;
    let mut bytes = Vec::with_capacity(size as usize);
    wave.take(size).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == size,
        "button sound changed while reading"
    );
    validate_wave_for(&mut std::io::Cursor::new(&bytes), size, true)?;
    Ok(bytes)
}

fn open_wave_for(path: &Path, cue: bool) -> Result<(File, u64)> {
    ensure!(path.is_file(), "{} is not a regular file", path.display());
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file(),
        "{} is not a regular file",
        path.display()
    );
    let size = metadata.len();
    validate_wave_for(&mut file, size, cue)
        .with_context(|| format!("validate {}", path.display()))?;
    file.rewind()?;
    Ok((file, size))
}

fn validate_wave_for(file: &mut (impl Read + Seek), size: u64, cue: bool) -> Result<()> {
    ensure!(
        !cue || size <= MAX_CUE_BYTES,
        "button sound must fit within 2 MiB including WAV metadata"
    );
    let mut riff = [0; 12];
    file.read_exact(&mut riff).context("read WAV header")?;
    ensure!(
        &riff[..4] == b"RIFF" && &riff[8..] == b"WAVE",
        "expected a RIFF WAV file"
    );
    let end = 8 + u64::from(u32::from_le_bytes(riff[4..8].try_into()?));
    ensure!(end == size, "WAV RIFF length does not match the file");
    let mut offset = 12;
    let mut pcm = None;
    let mut data_found = false;
    for _ in 0..128 {
        if offset == end {
            break;
        }
        ensure!(end - offset >= 8, "truncated WAV chunk header");
        file.seek(SeekFrom::Start(offset))?;
        let mut chunk = [0; 8];
        file.read_exact(&mut chunk)?;
        let length = u64::from(u32::from_le_bytes(chunk[4..].try_into()?));
        offset += 8 + length + (length & 1);
        ensure!(offset <= end, "WAV chunk exceeds the RIFF length");
        match &chunk[..4] {
            b"fmt " => {
                ensure!(
                    pcm.is_none() && matches!(length, 16 | 18),
                    "invalid WAV format chunk"
                );
                let mut format = [0; 18];
                file.read_exact(&mut format[..length as usize])?;
                pcm = Some(if cue {
                    validate_cue_format(format)?
                } else {
                    ensure!(
                        format[..16] == PCM_MONO_48KHZ && format[16..] == [0, 0],
                        "expected mono 48 kHz signed 16-bit PCM WAV"
                    );
                    (2, 96_000)
                });
            }
            b"data" => {
                let (block, bytes_per_second) =
                    pcm.context("WAV PCM data must follow its format")?;
                ensure!(
                    !data_found && length > 0 && length.is_multiple_of(block),
                    "invalid WAV PCM data chunk"
                );
                ensure!(
                    !cue || length <= bytes_per_second * MAX_CUE_SECONDS,
                    "button sound must be at most {MAX_CUE_SECONDS} seconds"
                );
                data_found = true;
            }
            _ => {}
        }
    }
    ensure!(offset == end, "WAV exceeds the chunk count limit");
    ensure!(data_found, "WAV has no PCM data");
    Ok(())
}

fn validate_cue_format(format: [u8; 18]) -> Result<(u64, u64)> {
    let encoding = u16::from_le_bytes([format[0], format[1]]);
    let channels = u16::from_le_bytes([format[2], format[3]]);
    let sample_rate = u32::from_le_bytes(format[4..8].try_into()?);
    let byte_rate = u32::from_le_bytes(format[8..12].try_into()?);
    let block = u16::from_le_bytes([format[12], format[13]]);
    let bits = u16::from_le_bytes([format[14], format[15]]);
    ensure!(
        encoding == 1
            && (1..=2).contains(&channels)
            && (8_000..=192_000).contains(&sample_rate)
            && bits == 16
            && block == 2 * channels
            && byte_rate == u32::from(block) * sample_rate
            && format[16..] == [0, 0],
        "button sound requires mono or stereo signed 16-bit PCM WAV at 8–192 kHz"
    );
    Ok((u64::from(block), u64::from(byte_rate)))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn validate_wave(file: &mut (impl Read + Seek), size: u64) -> Result<()> {
        validate_wave_for(file, size, false)
    }

    fn wave(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut wave = b"RIFF\0\0\0\0WAVE".to_vec();
        for &(name, data) in chunks {
            wave.extend(name);
            wave.extend((data.len() as u32).to_le_bytes());
            wave.extend(data);
            if !data.len().is_multiple_of(2) {
                wave.push(0);
            }
        }
        let length = (wave.len() - 8) as u32;
        wave[4..8].copy_from_slice(&length.to_le_bytes());
        wave
    }

    #[test]
    fn validates_pcm_metadata_with_padded_optional_chunks() -> Result<()> {
        let wave = wave(&[
            (b"JUNK", &[1]),
            (b"fmt ", &PCM_MONO_48KHZ),
            (b"data", &[1, 2]),
            (b"LIST", &[3, 4]),
        ]);
        validate_wave(&mut Cursor::new(&wave), wave.len() as u64)?;
        Ok(())
    }

    #[test]
    fn validates_large_pcm_data_using_only_the_header() -> Result<()> {
        let length = 960_000_000_u32;
        let mut header = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        header[4..8].copy_from_slice(&(length + 36).to_le_bytes());
        header.extend(PCM_MONO_48KHZ);
        header.extend(b"data");
        header.extend(length.to_le_bytes());
        validate_wave(&mut Cursor::new(header), u64::from(length) + 44)
    }

    #[test]
    fn rejects_inconsistent_or_unsupported_wav_files() {
        let mut stereo = PCM_MONO_48KHZ;
        stereo[2] = 2;
        let mut oversized_chunk = wave(&[(b"fmt ", &PCM_MONO_48KHZ), (b"data", &[1, 2])]);
        oversized_chunk[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        for invalid in [
            wave(&[(b"fmt ", &stereo), (b"data", &[1, 2])]),
            wave(&[(b"fmt ", &PCM_MONO_48KHZ), (b"data", &[1])]),
            wave(&[(b"fmt ", &PCM_MONO_48KHZ)]),
            wave(&[(b"data", &[1, 2]), (b"fmt ", &PCM_MONO_48KHZ)]),
            oversized_chunk,
        ] {
            assert!(validate_wave(&mut Cursor::new(&invalid), invalid.len() as u64).is_err());
        }
    }

    #[test]
    fn audio_paths_require_the_audio_namespace_and_a_valid_id() -> Result<()> {
        assert_eq!(
            AssetId::parse("audio/loop")?.audio_relative_path()?,
            Path::new("audio").join("loop.wav")
        );
        assert!(
            AssetId::parse("mesh/beacon")?
                .audio_relative_path()
                .is_err()
        );
        for path in [
            "audio/../loop",
            "audio/nul",
            "audio/loop.wav",
            "audio\\loop",
        ] {
            assert!(AssetId::parse(path).is_err(), "{path}");
        }
        Ok(())
    }
}
