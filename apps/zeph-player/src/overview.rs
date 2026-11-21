use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
};

use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use zeph_rhi::Extent;

pub(super) const OVERVIEW_NAME: &str = "overview.svg";
const THUMB_WIDTH: usize = 240;
const THUMB_HEIGHT: usize = 150;
const COLUMNS: usize = 4;
const MARGIN: usize = 24;
const GAP: usize = 16;
const HEADER: usize = 88;
const CARD_HEIGHT: usize = THUMB_HEIGHT + 48;

pub(super) struct Overview(BufWriter<File>);

impl Overview {
    pub fn new(directory: &Path, title: &str, scene_count: usize, tick: u64) -> Result<Self> {
        let columns = scene_count.clamp(1, COLUMNS);
        let rows = scene_count.div_ceil(COLUMNS);
        let width = 2 * MARGIN + columns * THUMB_WIDTH + (columns - 1) * GAP;
        let height = HEADER + rows * (CARD_HEIGHT + GAP) + MARGIN - GAP;
        let mut file = BufWriter::new(File::create_new(directory.join(OVERVIEW_NAME))?);
        let title = xml_text(title);
        writeln!(
            file,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" role="img">
<title>{title} — capture overview</title>
<rect width="100%" height="100%" fill="#101620"/>
<g font-family="system-ui, sans-serif">
<svg x="{MARGIN}" y="14" width="{}" height="34">
<text x="0" y="26" fill="#edf2f7" font-size="24" font-weight="600">{title}</text>
</svg>
<text x="{MARGIN}" y="62" fill="#a9bbcc" font-size="13">Fixed tick {tick} · {scene_count} scenes</text>"##,
            width - 2 * MARGIN,
        )?;
        Ok(Self(file))
    }

    pub fn add(
        &mut self,
        index: usize,
        title: &str,
        id: &str,
        filename: &str,
        extent: Extent,
        pixels: &[u8],
    ) -> Result<()> {
        let x = MARGIN + index % COLUMNS * (THUMB_WIDTH + GAP);
        let y = HEADER + index / COLUMNS * (CARD_HEIGHT + GAP);
        let title = xml_text(title);
        let png = thumbnail(extent, pixels)?;
        writeln!(
            self.0,
            r##"<a href="{filename}" aria-label="{title}" transform="translate({x} {y})">
<title>{title} ({id})</title>
<rect width="{THUMB_WIDTH}" height="{CARD_HEIGHT}" rx="7" fill="#1b2532"/>
<image width="{THUMB_WIDTH}" height="{THUMB_HEIGHT}" href="data:image/png;base64,{}"/>
<svg x="10" y="{THUMB_HEIGHT}" width="{}" height="48">
<text x="0" y="18" fill="#edf2f7" font-size="13" font-weight="600">{title}</text>
<text x="0" y="36" fill="#a9bbcc" font-size="11" font-family="monospace">{id}</text>
</svg>
</a>"##,
            STANDARD.encode(png),
            THUMB_WIDTH - 20,
        )?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        writeln!(self.0, "</g>\n</svg>")?;
        self.0.flush()?;
        Ok(())
    }
}

fn thumbnail(extent: Extent, pixels: &[u8]) -> Result<Vec<u8>> {
    let width = extent.width as usize;
    let height = extent.height as usize;
    ensure!(
        width >= THUMB_WIDTH
            && height >= THUMB_HEIGHT
            && width.checked_mul(height) == Some(pixels.as_chunks::<4>().0.len())
            && pixels.len().is_multiple_of(4),
        "invalid overview image"
    );
    let rgba = pixels.as_chunks::<4>().0;
    let mut reduced = Vec::with_capacity(THUMB_WIDTH * THUMB_HEIGHT * 4);
    for y in 0..THUMB_HEIGHT {
        let top = y * height / THUMB_HEIGHT;
        let bottom = (y + 1) * height / THUMB_HEIGHT;
        for x in 0..THUMB_WIDTH {
            let left = x * width / THUMB_WIDTH;
            let right = (x + 1) * width / THUMB_WIDTH;
            let count = (right - left) * (bottom - top);
            let mut channels = [0usize; 4];
            for row in top..bottom {
                for pixel in &rgba[row * width + left..row * width + right] {
                    for (sum, &channel) in channels.iter_mut().zip(pixel) {
                        *sum += usize::from(channel);
                    }
                }
            }
            reduced.extend(channels.map(|sum| ((sum + count / 2) / count) as u8));
        }
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, THUMB_WIDTH as u32, THUMB_HEIGHT as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&reduced)?;
    writer.finish()?;
    Ok(png)
}

fn xml_text(value: &str) -> String {
    let mut escaped = String::new();
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\t' | '\r' | '\n' => escaped.push(' '),
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => escaped.push('\u{fffd}'),
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_embeds_scaled_pngs_and_escapes_project_text() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let mut overview = Overview::new(directory.path(), "A & B", 1, 45)?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let pixels = [17, 137, 255, 255].repeat(960 * 600);
        overview.add(0, "<b> \"Model\"", "aux", "_aux.png", extent, &pixels)?;
        overview.finish()?;

        let sheet = std::fs::read_to_string(directory.path().join(OVERVIEW_NAME))?;
        assert!(sheet.contains("A &amp; B"));
        assert!(sheet.contains("Fixed tick 45"));
        assert!(sheet.contains(r##"href="_aux.png" aria-label="&lt;b&gt; &quot;Model&quot;""##));
        let payload = sheet
            .split_once("data:image/png;base64,")
            .unwrap()
            .1
            .split_once('"')
            .unwrap()
            .0;
        let png = STANDARD.decode(payload)?;
        let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info()?;
        assert_eq!(reader.info().width, THUMB_WIDTH as u32);
        assert_eq!(reader.info().height, THUMB_HEIGHT as u32);
        let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut decoded)?;
        assert_eq!(
            decoded,
            [17, 137, 255, 255].repeat(THUMB_WIDTH * THUMB_HEIGHT)
        );
        Ok(())
    }
}
