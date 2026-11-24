use std::{
    io::Cursor,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use zeph_rhi::{Extent, Renderer, ScreenVertex, TEMPORAL_SAMPLES};

use crate::args::Backend;

const REFRESH: Duration = Duration::from_millis(250);
const MAX_SAMPLES: usize = 1024;
const FONT: &[u8] = include_bytes!("../../../../projects/showcase/source/canvas-font.png");
const INK: [f32; 4] = [0.86, 0.94, 1.0, 1.0];
const OUTLINE: [f32; 4] = [0.005, 0.007, 0.012, 1.0];

#[derive(Default)]
pub(super) struct Stats {
    pub enabled: bool,
    previous: Option<Instant>,
    intervals: Vec<Duration>,
    total: Duration,
    prep: Duration,
    gpu_ns: f64,
    gpu_count: usize,
    latest: Option<Reading>,
    font: Option<Font>,
    vertices: Vec<ScreenVertex>,
    layout: Option<(Extent, u32)>,
    dirty: bool,
}

struct Reading {
    fps: f64,
    mean_ms: f64,
    p95_ms: f64,
    prep_ms: f64,
    gpu_ms: Option<f64>,
}

impl Stats {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    pub fn reset(&mut self) {
        self.previous = None;
        self.clear_batch();
        self.latest = None;
        self.dirty = true;
    }

    fn clear_batch(&mut self) {
        self.intervals.clear();
        self.total = Duration::ZERO;
        self.prep = Duration::ZERO;
        self.gpu_ns = 0.0;
        self.gpu_count = 0;
    }

    pub fn record(&mut self, presented: Instant, prep: Duration, gpu_ns: Option<f64>) {
        let Some(previous) = self.previous.replace(presented) else {
            return;
        };
        let interval = presented.duration_since(previous);
        self.intervals.push(interval);
        self.total += interval;
        self.prep += prep;
        if let Some(ns) = gpu_ns.filter(|ns| ns.is_finite() && *ns >= 0.0) {
            self.gpu_ns += ns;
            self.gpu_count += 1;
        }
        let count = self.intervals.len();
        if self.total < REFRESH && count < MAX_SAMPLES {
            return;
        }
        let p95 = (count * 95).div_ceil(100) - 1;
        let (_, p95, _) = self.intervals.select_nth_unstable(p95);
        let total_secs = self.total.as_secs_f64().max(f64::EPSILON);
        self.latest = Some(Reading {
            fps: count as f64 / total_secs,
            mean_ms: total_secs * 1000.0 / count as f64,
            p95_ms: p95.as_secs_f64() * 1000.0,
            prep_ms: self.prep.as_secs_f64() * 1000.0 / count as f64,
            gpu_ms: (self.gpu_count != 0).then(|| self.gpu_ns / self.gpu_count as f64 / 1e6),
        });
        self.clear_batch();
        self.dirty = true;
    }

    pub fn sync(
        &mut self,
        renderer: &mut dyn Renderer,
        extent: Extent,
        scale: f64,
        temporal: Option<u8>,
        gpu_timing: bool,
        backend: Backend,
    ) -> Result<()> {
        if !self.enabled {
            if self.layout.take().is_some() {
                renderer.set_screen_overlay(&[])?;
            }
            return Ok(());
        }
        let scale = (scale * 2.0).round().clamp(1.0, 5.0) as u32;
        let layout = (extent, scale);
        if self.layout == Some(layout) && !self.dirty {
            return Ok(());
        }
        let adapter = renderer.adapter_name();
        let api = match backend {
            Backend::Vulkan => "vulkan",
            Backend::Wgpu => adapter
                .rsplit_once(" (")
                .map_or("wgpu", |(_, api)| api.trim_end_matches(')')),
        };
        let aa = renderer.anti_aliasing().as_str();
        let resolution = format!("{}x{} | {} | AA {}", extent.width, extent.height, api, aa);
        let resolution = match temporal {
            Some(samples) => format!("{resolution} {samples}/{TEMPORAL_SAMPLES}"),
            None => resolution,
        };
        let (frame, cpu, gpu) = match &self.latest {
            Some(reading) => (
                format!(
                    "{:.1} FPS | {:.2} ms | p95 {:.2} ms",
                    reading.fps, reading.mean_ms, reading.p95_ms
                ),
                format!("CPU prep   {:>6.2} ms", reading.prep_ms),
                reading.gpu_ms.map_or_else(
                    || {
                        if gpu_timing {
                            "GPU timing unavailable".to_owned()
                        } else {
                            "GPU timing off".to_owned()
                        }
                    },
                    |ms| format!("GPU        {ms:>6.2} ms"),
                ),
            ),
            None => (
                "Measuring frame time".into(),
                "CPU prep   --".into(),
                "GPU        --".into(),
            ),
        };
        if self.font.is_none() {
            self.font = Some(Font::load()?);
        }
        self.font.as_ref().unwrap().draw(
            &mut self.vertices,
            extent,
            scale,
            &[&frame, &cpu, &gpu, &resolution],
        );
        renderer.set_screen_overlay(&self.vertices)?;
        self.layout = Some(layout);
        self.dirty = false;
        Ok(())
    }
}

struct Font([u8; 128 * 8]);

impl Font {
    fn load() -> Result<Self> {
        let mut reader = png::Decoder::new(Cursor::new(FONT)).read_info()?;
        let mut image = [0; 128 * 64 * 4];
        let info = reader.next_frame(&mut image)?;
        ensure!(
            info.width == 128
                && info.height == 64
                && info.color_type == png::ColorType::Rgba
                && info.bit_depth == png::BitDepth::Eight,
            "invalid screen overlay font"
        );
        let mut glyphs = [0u8; 128 * 8];
        for glyph in usize::from(b'!')..=usize::from(b'~') {
            let tile = glyph - usize::from(b'!');
            for row in 0..8 {
                let offset = ((tile / 16 * 8 + row) * 128 + tile % 16 * 8) * 4;
                for col in 0..8 {
                    if image[offset + col * 4 + 3] >= 128 {
                        glyphs[glyph * 8 + row] |= 1 << col;
                    }
                }
            }
        }
        Ok(Self(glyphs))
    }

    fn draw(&self, out: &mut Vec<ScreenVertex>, extent: Extent, scale: u32, lines: &[&str]) {
        out.clear();
        let left = 8 * scale;
        let top = left;
        let width = extent.width.saturating_sub(left * 2);
        let cap = (width / (scale * 8)).min(48) as usize;
        let rows = lines.len() as u32;
        if cap < 12 || extent.height < top * 2 + rows * 10 * scale {
            return;
        }
        let mut quad = |x: u32, y: u32, w: u32, h: u32, color| {
            let clip = |x: u32, y: u32| {
                [
                    2.0 * x as f32 / extent.width as f32 - 1.0,
                    1.0 - 2.0 * y as f32 / extent.height as f32,
                ]
            };
            let corners = [
                clip(x, y),
                clip(x + w, y),
                clip(x, y + h),
                clip(x + w, y + h),
            ];
            out.extend([0, 2, 1, 1, 2, 3].map(|i| ScreenVertex {
                clip: corners[i],
                color,
            }));
        };
        for (border, color) in [(scale.div_ceil(2), OUTLINE), (0, INK)] {
            for (row, line) in lines.iter().enumerate() {
                for (col, glyph) in line.bytes().take(cap).enumerate() {
                    let glyph = usize::from(if glyph.is_ascii() { glyph } else { b'?' });
                    let x = left + col as u32 * 8 * scale;
                    let y = top + row as u32 * 10 * scale;
                    for (line, &bits) in self.0[glyph * 8..glyph * 8 + 8].iter().enumerate() {
                        let mut bits = u16::from(bits);
                        while bits != 0 {
                            let col = bits.trailing_zeros();
                            let len = (bits >> col).trailing_ones();
                            quad(
                                x + col * scale - border,
                                y + line as u32 * scale - border,
                                len * scale + 2 * border,
                                scale + 2 * border,
                                color,
                            );
                            bits &= !(((1 << len) - 1) << col);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presented_intervals_drive_fps_and_hide_missing_gpu_samples() {
        let mut stats = Stats::new(true);
        let start = Instant::now();
        for frame in 0..=16 {
            stats.record(
                start + Duration::from_millis(frame * 16),
                Duration::from_millis(2),
                None,
            );
        }
        let reading = stats.latest.as_ref().unwrap();
        assert_eq!(
            (reading.fps, reading.p95_ms, reading.prep_ms),
            (62.5, 16.0, 2.0)
        );
        assert_eq!(reading.gpu_ms, None);
        stats.reset();
        stats.record(start + Duration::from_secs(30), Duration::ZERO, None);
        assert!(stats.latest.is_none());
    }

    #[test]
    fn embedded_font_produces_bounded_geometry() -> Result<()> {
        let font = Font::load()?;
        let rows = |glyph| &font.0[usize::from(glyph) * 8..][..8];
        assert_eq!(rows(b'F'), &[62, 2, 2, 30, 2, 2, 2, 0]);
        assert_eq!(rows(b'0'), &[28, 34, 50, 42, 38, 34, 28, 0]);
        assert_eq!(rows(b' '), &[0; 8]);
        let mut vertices = Vec::new();
        font.draw(
            &mut vertices,
            Extent {
                width: 960,
                height: 600,
            },
            2,
            &["60 FPS"],
        );
        assert!(vertices.len() > 6 && vertices.len() <= zeph_rhi::MAX_SCREEN_OVERLAY_VERTICES);
        assert!(
            vertices
                .iter()
                .all(|v| v.clip.iter().all(|x| (-1.0..=1.0).contains(x)))
        );
        assert_eq!(vertices[0].color, OUTLINE);
        assert_eq!(vertices.last().unwrap().color, INK);
        let wide = "W".repeat(48);
        font.draw(
            &mut vertices,
            Extent {
                width: 1920,
                height: 1080,
            },
            2,
            &[wide.as_str(); 4],
        );
        assert!(vertices.len() <= zeph_rhi::MAX_SCREEN_OVERLAY_VERTICES);
        Ok(())
    }
}
