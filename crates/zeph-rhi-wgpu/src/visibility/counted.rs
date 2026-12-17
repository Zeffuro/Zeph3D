use std::sync::OnceLock;

use wgpu::{BufferUsages as Usage, util::DeviceExt};
use zeph_rhi::{AlphaMode, Draw};

use super::DRAW_BYTES;

pub(super) fn argument_usage() -> Usage {
    let flags = Usage::STORAGE | Usage::INDIRECT;
    if cfg!(test) {
        flags | Usage::COPY_SRC
    } else {
        flags
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Standard,
    Count,
    Compact,
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("ZEPH_INDIRECT_MODE").as_deref() {
        Ok("count") => Mode::Count,
        Ok("compact") => Mode::Compact,
        _ => Mode::Standard,
    })
}

pub(crate) fn requested() -> bool {
    mode() != Mode::Standard
}

#[cfg(test)]
pub(crate) fn check_selection(device: &wgpu::Device, len: usize, counted: Option<&Counted>) {
    let active = requested()
        && device
            .features()
            .contains(wgpu::Features::MULTI_DRAW_INDIRECT_COUNT)
        && len <= max_draws(device) as usize;
    assert_eq!(counted.is_some(), active);
    if let Some(counted) = counted {
        assert_eq!(counted.compact.is_some(), mode() == Mode::Compact);
    }
}

fn max_draws(device: &wgpu::Device) -> u32 {
    match device.adapter_info().backend {
        wgpu::Backend::Dx12 => u32::MAX,
        #[cfg(any(windows, target_os = "linux"))]
        wgpu::Backend::Vulkan => {
            // Counted draws must fit the native limit even on adapters without multiDrawIndirect.
            let Some(hal) = (unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }) else {
                return 0;
            };
            let instance = hal.shared_instance().raw_instance();
            let properties =
                unsafe { instance.get_physical_device_properties(hal.raw_physical_device()) };
            properties.limits.max_draw_indirect_count
        }
        _ => 0,
    }
}

pub(crate) struct Counted {
    limit: wgpu::Buffer,
    compact: Option<Compact>,
}

struct Compact {
    counts: wgpu::Buffer,
    #[cfg(test)]
    jobs: Vec<[u32; 4]>,
    pipeline: wgpu::ComputePipeline,
    bindings: wgpu::BindGroup,
    commands: wgpu::Buffer,
    dispatch: u32,
    runs: Vec<[Span; 3]>,
}

#[derive(Clone, Copy, Default)]
struct Span {
    length: u32,
    job: u32,
    offset: u32,
}

const CHUNK: u32 = 64;

#[derive(Default)]
struct Plan {
    runs: Vec<[Span; 3]>,
    jobs: Vec<[u32; 4]>,
    slots: u32,
}

impl Plan {
    fn new(draws: &[Draw]) -> Self {
        let mut plan = Self {
            runs: vec![Default::default(); draws.len()],
            ..Default::default()
        };
        // Surface, shaded and depth-only passes can share identical runs.
        for pass in 0..3 {
            let mut first = 0;
            while first < draws.len() {
                let draw = draws[first];
                if draw.alpha == AlphaMode::Blend || (pass == 2 && draw.alpha != AlphaMode::Opaque)
                {
                    first += 1;
                    continue;
                }
                let textures = pass == 1 || draw.alpha.is_masked();
                let mut end = first + 1;
                while let Some(&next) = draws.get(end) {
                    if draw.alpha != next.alpha
                        || (pass != 2
                            && draw.is_solid_hdr_material() != next.is_solid_hdr_material())
                        || (textures
                            && draw.lighting_material_bindings()
                                != next.lighting_material_bindings())
                    {
                        break;
                    }
                    end += 1;
                }
                plan.insert(first, end);
                first = end;
            }
        }
        plan
    }

    fn insert(&mut self, first: usize, end: usize) {
        let length = (end - first) as u32;
        let entries = &mut self.runs[first];
        if entries.iter().any(|r| r.length == length) {
            return;
        }
        *entries.iter_mut().find(|r| r.length == 0).unwrap() = Span {
            length,
            job: self.jobs.len() as u32,
            offset: self.slots,
        };
        for start in (first as u32..end as u32).step_by(CHUNK as usize) {
            let limit = (start + CHUNK).min(end as u32);
            self.jobs.push([start, limit, self.slots, 0]);
            self.slots += limit - start;
        }
    }

    fn fits(&self, limits: &wgpu::Limits) -> bool {
        let capacity = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        !self.jobs.is_empty()
            && self.jobs.len().div_ceil(64) <= limits.max_compute_workgroups_per_dimension as usize
            && u64::from(self.slots) * DRAW_BYTES <= capacity
    }
}

impl Counted {
    pub(super) fn new(
        device: &wgpu::Device,
        source: &wgpu::Buffer,
        draws: &[Draw],
    ) -> Option<Self> {
        if draws.is_empty()
            || !requested()
            || !device
                .features()
                .contains(wgpu::Features::MULTI_DRAW_INDIRECT_COUNT)
            || draws.len() > max_draws(device) as usize
        {
            return None;
        }
        let compact = (mode() == Mode::Compact)
            .then(|| Plan::new(draws))
            .filter(|plan| plan.fits(&device.limits()))
            .map(|plan| Self::compact(device, source, plan));
        let limit = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Indirect command limit"),
            contents: bytemuck::bytes_of(&(draws.len() as u32)),
            usage: Usage::INDIRECT,
        });
        Some(Self { limit, compact })
    }

    fn compact(device: &wgpu::Device, source: &wgpu::Buffer, plan: Plan) -> Compact {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Indirect compaction"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../../shaders/visibility/compact_draws.wgsl").into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Compact visible indexed commands"),
            layout: None,
            module: &shader,
            entry_point: Some("compact"),
            compilation_options: Default::default(),
            cache: None,
        });
        let runs = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Indirect command spans"),
            contents: bytemuck::cast_slice(&plan.jobs),
            usage: Usage::STORAGE,
        });
        let output = |label, size| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: argument_usage(),
                mapped_at_creation: false,
            })
        };
        let commands = output("Visible commands", u64::from(plan.slots) * DRAW_BYTES);
        let counts = output("Visible command counts", plan.jobs.len() as u64 * 4);
        let bindings = super::lod_cull::bind_cull_buffers(
            device,
            &pipeline,
            [(0, source), (1, &runs), (2, &commands), (3, &counts)],
        );
        Compact {
            counts,
            pipeline,
            bindings,
            commands,
            dispatch: plan.jobs.len().div_ceil(64) as u32,
            #[cfg(test)]
            jobs: plan.jobs,
            runs: plan.runs,
        }
    }

    pub(super) fn encode(&self, pass: &mut wgpu::ComputePass<'_>) {
        if let Some(compact) = &self.compact {
            pass.set_pipeline(&compact.pipeline);
            pass.set_bind_group(0, &compact.bindings, &[]);
            pass.dispatch_workgroups(compact.dispatch, 1, 1);
        }
    }

    pub(crate) fn issue(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        source: &wgpu::Buffer,
        first: usize,
        end: usize,
    ) -> usize {
        let length = (end - first) as u32;
        let run = self.compact.as_ref().and_then(|compact| {
            let span = compact.runs[first].iter().find(|r| r.length == length)?;
            Some((compact, span))
        });
        let Some((compact, span)) = run else {
            // Material edits can split a cached run. Keep counted draws throughout the
            // pass because lavapipe can retain the previous count for a plain draw.
            pass.multi_draw_indexed_indirect_count(
                source,
                first as u64 * DRAW_BYTES,
                &self.limit,
                0,
                length,
            );
            return 1;
        };
        let calls = length.div_ceil(CHUNK);
        for i in 0..calls {
            let offset = i * CHUNK;
            pass.multi_draw_indexed_indirect_count(
                &compact.commands,
                u64::from(span.offset + offset) * DRAW_BYTES,
                &compact.counts,
                u64::from(span.job + i) * 4,
                (length - offset).min(CHUNK),
            );
        }
        calls as usize
    }
}

#[cfg(test)]
mod readback;

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(alpha: AlphaMode) -> Draw {
        Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: None,
            alpha,
        }
    }

    #[test]
    fn runs_share_exact_spans_and_skip_blends() {
        let mut draws = vec![draw(AlphaMode::Opaque); 132];
        draws[129].alpha = AlphaMode::Blend;
        draws[130].alpha = AlphaMode::Mask;
        let plan = Plan::new(&draws);
        assert_eq!(plan.slots, 131);
        assert_eq!(
            plan.jobs,
            [
                [0, 64, 0, 0],
                [64, 128, 64, 0],
                [128, 129, 128, 0],
                [130, 131, 129, 0],
                [131, 132, 130, 0],
            ]
        );
        assert_eq!(plan.runs[0][0].length, 129);
        assert_eq!(plan.runs[129][0].length, 0);
        assert_eq!(plan.runs[130][0].job, 3);
    }

    #[test]
    fn command_storage_and_dispatch_limits_preserve_the_fixed_count_path() {
        let draws = [draw(AlphaMode::Mask), draw(AlphaMode::Opaque)].repeat(33);
        let plan = Plan::new(&draws);
        let mut limits = wgpu::Limits {
            max_compute_workgroups_per_dimension: 2,
            max_storage_buffer_binding_size: 66 * DRAW_BYTES,
            ..wgpu::Limits::downlevel_defaults()
        };
        assert!(plan.fits(&limits));
        limits.max_compute_workgroups_per_dimension = 1;
        assert!(!plan.fits(&limits));
        limits.max_compute_workgroups_per_dimension = 2;
        limits.max_storage_buffer_binding_size -= 1;
        assert!(!plan.fits(&limits));
        assert!(!Plan::new(&[draw(AlphaMode::Blend)]).fits(&limits));
    }
}
