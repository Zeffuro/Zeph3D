use std::io;

use anyhow::{Context, Result, ensure};
use ktx2::{Header, LevelIndex, Reader};
use ruzstd::decoding::{
    StreamingDecoder,
    errors::{FrameDecoderError, ReadFrameHeaderError},
};

use super::{MAX_TEXTURE_DIMENSION, mip_bytes};

pub(super) fn inflate(mut input: &[u8], mut output: &mut [u8]) -> Result<()> {
    let window = mip_bytes(MAX_TEXTURE_DIMENSION, MAX_TEXTURE_DIMENSION, 0, 1, 4);
    while !input.is_empty() {
        let mut stream = match StreamingDecoder::new_with_max_window_size(input, window) {
            Ok(stream) => stream,
            Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame {
                length,
                ..
            })) => {
                input = input
                    .get(8..)
                    .and_then(|payload| payload.get(length as usize..))
                    .context("truncated skippable Zstandard frame")?;
                continue;
            }
            Err(error) => return Err(error).context("open Zstandard frame"),
        };
        // A zero content size can be explicit or omitted.
        let expected = (input[4] & 0xe0 != 0).then(|| stream.decoder.content_size());
        ensure!(
            expected.is_none_or(|size| size <= output.len() as u64),
            "Zstandard frame exceeds the remaining mip size"
        );
        let written = io::copy(&mut stream, &mut output).context("decode bounded Zstandard mip")?;
        ensure!(
            expected.is_none_or(|size| size == written),
            "Zstandard frame length does not match its header"
        );
        if let Some(checksum) = stream.decoder.get_checksum_from_data() {
            ensure!(
                stream.decoder.get_calculated_checksum() == Some(checksum),
                "Zstandard frame checksum mismatch"
            );
        }
        input = stream.into_inner();
    }
    ensure!(output.is_empty(), "Zstandard mip has too few decoded bytes");
    Ok(())
}

pub(super) fn inflate_uastc(reader: &Reader<&[u8]>, first_level: u32) -> Result<Vec<u8>> {
    let mut header = reader.header();
    let dfd_start = header.index.dfd_byte_offset as usize;
    let dfd = &reader.data()[dfd_start..dfd_start + header.index.dfd_byte_length as usize];
    header.pixel_width = (header.pixel_width >> first_level).max(1);
    header.pixel_height = (header.pixel_height >> first_level).max(1);
    header.level_count -= first_level;
    let index_end = Header::LENGTH + LevelIndex::LENGTH * header.level_count as usize;
    header.supercompression_scheme = None;
    header.index.dfd_byte_offset = index_end as u32;
    header.index.kvd_byte_offset = 0;
    header.index.kvd_byte_length = 0;

    // Keep the asset's compressed payload. Basis receives a temporary raw UASTC container.
    let levels = reader
        .levels()
        .skip(first_level as usize)
        .collect::<Vec<_>>();
    let data_start = (index_end + dfd.len()).next_multiple_of(16);
    let total = data_start
        + levels
            .iter()
            .map(|level| level.uncompressed_byte_length as usize)
            .sum::<usize>();
    let mut raw = vec![0; total];
    raw[..Header::LENGTH].copy_from_slice(&header.as_bytes());
    raw[index_end..index_end + dfd.len()].copy_from_slice(dfd);
    let mut end = total;
    for (index, level) in levels.into_iter().enumerate() {
        let start = end - level.uncompressed_byte_length as usize;
        inflate(level.data, &mut raw[start..end])
            .with_context(|| format!("inflate UASTC mip {}", first_level as usize + index))?;
        let entry = LevelIndex {
            byte_offset: start as u64,
            byte_length: level.uncompressed_byte_length,
            uncompressed_byte_length: level.uncompressed_byte_length,
        };
        let offset = Header::LENGTH + LevelIndex::LENGTH * index;
        raw[offset..offset + LevelIndex::LENGTH].copy_from_slice(&entry.as_bytes());
        end = start;
    }
    debug_assert_eq!(end, data_start);
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use ruzstd::encoding::{CompressionLevel, compress_to_vec};

    use super::*;

    #[test]
    fn zstandard_requires_exact_bytes_and_checks_frame_integrity() -> Result<()> {
        let bytes: &[u8] = b"bounded mip";
        let frame = compress_to_vec(bytes, CompressionLevel::Fastest);
        let mut output = [0u8; 11];
        inflate(&frame, &mut output)?;
        assert_eq!(output, bytes);
        assert!(inflate(&frame, &mut output[..10]).is_err());
        assert!(inflate(&frame, &mut [0; 12]).is_err());

        let mut bad_checksum = frame.clone();
        assert_ne!(bad_checksum[4] & 4, 0);
        *bad_checksum.last_mut().unwrap() ^= 1;
        let error = inflate(&bad_checksum, &mut output).unwrap_err();
        assert!(error.to_string().contains("checksum mismatch"), "{error:#}");

        let mut joined = frame.clone();
        joined.extend([0x50, 0x2a, 0x4d, 0x18, 1, 0, 0, 0, 0]);
        joined.extend(&frame);
        let mut pair = [0u8; 22];
        inflate(&joined, &mut pair)?;
        assert_eq!(pair.as_slice(), bytes.repeat(2));
        assert!(inflate(&joined, &mut output).is_err());
        assert!(inflate(&joined[..joined.len() - 1], &mut pair).is_err());
        Ok(())
    }

    #[test]
    fn zstandard_rejects_oversized_window_before_decoding() {
        let window = [0x28, 0xb5, 0x2f, 0xfd, 0x00, 0xf8];
        let error = inflate(&window, &mut [0; 4]).unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<FrameDecoderError>(),
                Some(FrameDecoderError::WindowSizeTooBig { .. })
            ),
            "{error:#}"
        );
    }

    #[test]
    fn zstandard_checks_an_explicit_zero_content_size() {
        let declares_empty = [
            0x28, 0xb5, 0x2f, 0xfd, 0x80, 0x00, 0, 0, 0, 0, 0x09, 0, 0, 42,
        ];
        let error = inflate(&declares_empty, &mut [0; 1]).unwrap_err();
        assert!(error.to_string().contains("does not match its header"));
    }
}
