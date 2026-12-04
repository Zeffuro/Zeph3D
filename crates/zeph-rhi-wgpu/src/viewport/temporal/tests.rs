use std::{sync::mpsc, time::Duration};

use anyhow::Context;
use zeph_rhi::{AlphaMode, Draw, Vertex};

use super::{super::WgpuViewport, *};

mod affine;
mod hdr;
mod indexed;
mod materials;
mod sprite_outline;
mod standalone;
mod terrain;

const EXTENT: Extent = Extent {
    width: 64,
    height: 64,
};
const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

#[test]
#[ignore = "requires a native wgpu adapter"]
fn viewport_temporal_accumulates_and_rejects_disoccluded_history() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        ..Default::default()
    }))?;
    let info = device.adapter_info();
    println!("{} ({})", info.name, info.backend.to_str());

    let mut viewport = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
    let mut other = WgpuViewport::new(&adapter, &device, &queue, EXTENT)?;
    assert!(viewport.temporal.is_none());
    let points = [[4.25, 4.375], [58.75, 4.375], [4.25, 58.9375]];
    let mut edge = Geometry::new(EXTENT);
    edge.extend(points, 0.5, RED, [0.0; 2]);
    let ordinary_report = viewport.draw_with_diagnostics(edge.frame(&edge.draws()), 1)?;
    let ordinary_graph = ordinary_report
        .graph
        .context("missing ordinary frame graph")?;
    assert_eq!(ordinary_graph.passes()[0].name(), "upload frame vertices");
    assert_eq!(ordinary_graph.passes()[0].writes().len(), 1);
    let ordinary = display(&viewport)?;
    let temporal_report = viewport
        .draw_temporal(edge.frame(&edge.draws()), &edge.motion, true, Some(2))?
        .context("missing temporal submission")?;
    assert_eq!(temporal_report.samples, 1);
    let temporal_graph = temporal_report
        .diagnostics
        .unwrap()
        .graph
        .context("missing temporal frame graph")?;
    assert_eq!(
        temporal_graph.passes()[0].name(),
        "upload temporal frame inputs"
    );
    assert_eq!(temporal_graph.passes()[0].writes().len(), 3);
    let first = display(&viewport)?;
    assert_eq!(first, ordinary);
    for samples in 2..=TEMPORAL_SAMPLES {
        assert_eq!(edge.submit(&mut viewport, true)?, samples);
    }
    let settled = display(&viewport)?;
    assert_edge_improvement(&first, &settled, points);
    assert_eq!(pixel(&settled, EXTENT, [20, 20]), [255, 0, 0, 255]);
    for _ in 0..TEMPORAL_SAMPLES {
        assert_eq!(edge.submit(&mut viewport, true)?, TEMPORAL_SAMPLES);
        assert_edge_improvement(&first, &display(&viewport)?, points);
    }

    assert_eq!(edge.submit(&mut other, true)?, 1);
    assert_eq!(display(&other)?, first);
    assert_eq!(edge.submit(&mut viewport, false)?, 1);
    assert_eq!(display(&viewport)?, first);
    assert_eq!(edge.submit(&mut viewport, true)?, 2);
    let slot = viewport.temporal.as_ref().unwrap().write;
    assert!(
        viewport
            .draw_temporal(edge.frame(&edge.draws()), &edge.motion[..1], true, None)
            .is_err()
    );
    assert_eq!(viewport.temporal.as_ref().unwrap().write, slot);
    assert_eq!(edge.submit(&mut viewport, true)?, 3);
    viewport.draw(edge.frame(&edge.draws()))?;
    assert_eq!(edge.submit(&mut viewport, true)?, 1);
    assert_eq!(display(&viewport)?, first);

    verify_motion(&mut viewport)?;
    let size = Extent {
        width: 80,
        height: 48,
    };
    assert!(viewport.resize(size)?);
    assert!(viewport.temporal.is_none());
    assert!(other.resize(size)?);
    let mut resized_edge = Geometry::new(size);
    resized_edge.extend(points, 0.5, RED, [0.0; 2]);
    assert_eq!(resized_edge.submit(&mut viewport, true)?, 1);
    assert_eq!(resized_edge.submit(&mut other, true)?, 1);
    assert_eq!(display(&viewport)?, display(&other)?);

    if features.contains(wgpu::Features::TIMESTAMP_QUERY) {
        time_passes(&mut viewport)?;
    }
    Ok(())
}

fn assert_prior_pose_upload(graph: &CompiledGraph, raster: &str, name: &str, uploaded: bool) {
    use zeph_rhi::Usage;
    let pass = graph
        .passes()
        .iter()
        .find(|pass| pass.name() == raster)
        .unwrap();
    let &(poses, usage) = pass
        .reads()
        .iter()
        .find(|&&(id, _)| graph.resource(id).unwrap().name() == name)
        .expect("temporal raster reads the previous poses");
    assert_eq!(usage, Usage::StorageRead);
    assert_eq!(
        graph.passes()[0].writes().contains(&(poses, Usage::Upload)),
        uploaded
    );
}

fn assert_edge_improvement(first: &[u8], settled: &[u8], points: [[f32; 2]; 3]) {
    let reference = |x: u32, y: u32| {
        let [a, b, c] = points;
        let mut covered = 0;
        for sy in 0..32 {
            for sx in 0..32 {
                let x = x as f32 + (sx as f32 + 0.5) / 32.0;
                let y = y as f32 + (sy as f32 + 0.5) / 32.0;
                if x >= a[0]
                    && y >= a[1]
                    && (x - a[0]) / (b[0] - a[0]) + (y - a[1]) / (c[1] - a[1]) < 1.0
                {
                    covered += 1;
                }
            }
        }
        covered as f32 / 1024.0
    };
    let linear = |value: u8| {
        let srgb = f32::from(value) / 255.0;
        if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        }
    };
    let mut errors = [[0.0; 2]; 2];
    let mut counts = [0; 2];
    for y in 4..59 {
        for x in 4..59 {
            let coverage = reference(x, y);
            if !(0.0 < coverage && coverage < 1.0) {
                continue;
            }
            let group = usize::from(x != 4 && y != 4);
            counts[group] += 1;
            for (image, error) in [first, settled].into_iter().zip(&mut errors[group]) {
                *error += (linear(pixel(image, EXTENT, [x, y])[0]) - coverage).abs();
            }
        }
    }
    for (name, ([first, settled], count)) in ["subpixel axis", "diagonal"]
        .into_iter()
        .zip(errors.into_iter().zip(counts))
    {
        let [first, settled] = [first, settled].map(|error| error / count as f32);
        println!("{name} mean coverage error ({count} pixels): {first:.4} -> {settled:.4}");
        assert!(count > 40 && settled < first * 0.6);
    }
}

fn verify_motion(viewport: &mut WgpuViewport) -> Result<()> {
    let mut prior = Geometry::new(EXTENT);
    prior.quad([5.0, 5.0, 60.0, 60.0], 0.25, BLUE, [0.0; 2]);
    prior.quad([22.3, 25.85, 37.5, 40.5], 0.75, RED, [0.0; 2]);
    assert_eq!(prior.submit(viewport, false)?, 1);
    for _ in 1..TEMPORAL_SAMPLES {
        prior.submit(viewport, true)?;
    }
    let old = [30, 32];
    let uncovered_edge = [37, 32];
    let new = [46, 32];
    assert_eq!(pixel(&display(viewport)?, EXTENT, old), [255, 0, 0, 255]);

    let mut moved = Geometry::new(EXTENT);
    moved.quad([5.0, 5.0, 60.0, 60.0], 0.25, BLUE, [0.0; 2]);
    moved.quad([38.3, 25.85, 53.5, 40.5], 0.75, RED, [16.0, 0.0]);
    assert_eq!(moved.submit(viewport, true)?, TEMPORAL_SAMPLES);
    let now = display(viewport)?;
    assert_eq!(pixel(&now, EXTENT, old), [0, 0, 255, 255]);
    assert_eq!(pixel(&now, EXTENT, uncovered_edge), [0, 0, 255, 255]);
    assert_eq!(pixel(&now, EXTENT, new), [255, 0, 0, 255]);
    let state = viewport.temporal.as_ref().unwrap();
    let history = &state.history[state.write ^ 1].color;
    let accumulated = readback(viewport, history, 8)?;
    let sample_count = |[x, y]: [u32; 2]| {
        let start = ((y * EXTENT.width + x) * 8 + 6) as usize;
        u16::from_le_bytes(accumulated[start..start + 2].try_into().unwrap())
    };
    assert_eq!(
        sample_count(old),
        0x3c00,
        "disocclusion must restart at 1 sample"
    );
    assert_eq!(
        sample_count(new),
        0x4800,
        "motion must retain 8 samples from the old position"
    );
    println!("moving foreground retained eight samples, disoccluded background restarted at one");
    Ok(())
}

struct Geometry {
    extent: Extent,
    vertices: Vec<Vertex>,
    motion: Vec<MotionVertex>,
}

impl Geometry {
    fn new(extent: Extent) -> Self {
        Self {
            extent,
            vertices: Vec::new(),
            motion: Vec::new(),
        }
    }

    fn extend<const N: usize>(
        &mut self,
        points: [[f32; 2]; N],
        depth: f32,
        color: [f32; 4],
        [dx, dy]: [f32; 2],
    ) {
        let width = self.extent.width as f32;
        let height = self.extent.height as f32;
        let project = |x, y| [x * 2.0 / width - 1.0, 1.0 - y * 2.0 / height, depth, 1.0];
        for [x, y] in points {
            let current_clip = project(x, y);
            self.vertices.push(Vertex {
                clip_position: current_clip,
                color,
                ..Default::default()
            });
            self.motion.push(MotionVertex {
                current_clip,
                previous_clip: project(x - dx, y - dy),
                history_valid: 1,
            });
        }
    }

    fn quad(&mut self, [x0, y0, x1, y1]: [f32; 4], depth: f32, color: [f32; 4], delta: [f32; 2]) {
        let [a, b, c, d] = [[x0, y0], [x1, y0], [x0, y1], [x1, y1]];
        self.extend([a, b, c, b, d, c], depth, color, delta);
    }

    fn draws(&self) -> [Draw; 1] {
        [Draw {
            first_vertex: 0,
            vertex_count: self.vertices.len() as u32,
            texture: None,
            alpha: AlphaMode::Opaque,
        }]
    }

    fn frame<'a>(&'a self, draws: &'a [Draw]) -> Frame<'a> {
        Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &self.vertices,
            material_details: &[],
            material_uvs: &[],
            draws,
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        }
    }

    fn submit(&self, viewport: &mut WgpuViewport, continuous: bool) -> Result<u8> {
        Ok(viewport
            .draw_temporal(self.frame(&self.draws()), &self.motion, continuous, None)?
            .context("temporal viewport was unavailable")?
            .samples)
    }
}

fn pixel(bytes: &[u8], extent: Extent, [x, y]: [u32; 2]) -> [u8; 4] {
    let offset = ((y * extent.width + x) * 4) as usize;
    bytes[offset..offset + 4].try_into().unwrap()
}

pub(in crate::viewport) fn display(viewport: &WgpuViewport) -> Result<Vec<u8>> {
    readback(viewport, viewport.display_view(), 4)
}

pub(super) fn readback(
    viewport: &WgpuViewport,
    view: &wgpu::TextureView,
    bytes_per_pixel: u32,
) -> Result<Vec<u8>> {
    let device = &viewport.render.device;
    let texture = view.texture();
    let size = texture.size();
    let width = size.width * bytes_per_pixel;
    let pitch = width.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Viewport temporal test staging"),
        size: u64::from(pitch) * u64::from(size.height),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pitch),
                rows_per_image: None,
            },
        },
        size,
    );
    let submission = viewport.render.queue.submit([encoder.finish()]);
    let slice = staging.slice(..);
    let (sender, receiver) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(5)),
    })?;
    receiver
        .try_recv()
        .context("missing temporal readback callback")??;
    Ok(slice
        .get_mapped_range()
        .chunks_exact(pitch as usize)
        .flat_map(|row| row[..width as usize].iter().copied())
        .collect())
}

fn time_passes(viewport: &mut WgpuViewport) -> Result<()> {
    let size = Extent {
        width: 960,
        height: 600,
    };
    viewport.resize(size)?;
    let mut geometry = Geometry::new(size);
    for index in 0..32 {
        let x = 14.0 + (index % 8) as f32 * 119.0;
        let y = 14.0 + (index / 8) as f32 * 146.0;
        geometry.quad([x, y, x + 104.0, y + 127.0], 0.5, RED, [0.0; 2]);
    }
    for _ in 0..8 {
        geometry.submit(viewport, true)?;
    }
    let device = &viewport.render.device;
    let queue = &viewport.render.queue;
    let temporal = viewport.temporal.as_mut().unwrap();
    temporal.timing = Some(crate::timing::Timing::new(device, queue)?);
    let draws = geometry.draws();
    let frame = geometry.frame(&draws);
    let mut durations = [[0.0; 32]; 3];
    for index in 0..32 {
        let mut encoder = device.create_command_encoder(&Default::default());
        temporal.encode(
            &viewport.render,
            &mut encoder,
            &viewport.targets.color.render,
            Input {
                frame,
                vertices: &geometry.motion,
                continuous: true,
                indexed_blend: None,
                visualize_motion: false,
            },
        )?;
        let timing = temporal.timing.as_ref().unwrap();
        timing.resolve::<3>(&mut encoder);
        let submission = queue.submit([encoder.finish()]);
        for (samples, ns) in durations
            .iter_mut()
            .zip(timing.read::<3>(device, submission)?)
        {
            samples[index] = ns;
        }
        temporal.commit();
    }
    let [raster, resolve, present] = durations.map(|mut pass| {
        pass.sort_by(f64::total_cmp);
        (pass[15] + pass[16]) / 2000.0
    });
    println!(
        "temporal 960x600, 64 triangles, 32 frames, median GPU microseconds: raster {raster:.3}, resolve {resolve:.3}, present {present:.3}"
    );
    Ok(())
}
