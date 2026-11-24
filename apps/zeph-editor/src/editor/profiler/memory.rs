use std::time::Instant;

use eframe::{egui, egui_wgpu};
use serde::Serialize;
use zeph_rhi_wgpu::{BudgetSource, GpuMemoryReport};

use super::Profiler;

#[derive(Serialize)]
pub(in crate::editor) struct GpuMemorySample {
    pub(super) query_cpu_ns: u64,
    #[serde(flatten)]
    pub(super) report: GpuMemoryReport,
}

impl GpuMemorySample {
    pub(in crate::editor) fn capture(state: &egui_wgpu::RenderState) -> Self {
        let started = Instant::now();
        let report = GpuMemoryReport::capture(&state.adapter, &state.device);
        let query_cpu_ns = started.elapsed().as_nanos().try_into().unwrap_or(u64::MAX);
        Self {
            query_cpu_ns,
            report,
        }
    }
}

impl Profiler {
    pub(super) fn show_gpu_memory(
        &mut self,
        ui: &mut egui::Ui,
        capture: Option<impl FnOnce() -> GpuMemorySample>,
    ) {
        ui.collapsing("GPU memory", |ui| {
            let available = capture.is_some();
            let clicked = ui
                .add_enabled(available, egui::Button::new("Sample GPU memory"))
                .clicked();
            if clicked && let Some(capture) = capture {
                self.gpu_memory = Some(capture());
            }
            let Some(sample) = &self.gpu_memory else {
                ui.weak(if available {
                    "No snapshot"
                } else {
                    "GPU memory unavailable"
                });
                return;
            };
            let report = &sample.report;
            ui.label(format!("{} · {}", report.adapter, report.backend));
            if let Some(allocator) = &report.allocator {
                ui.label(format!(
                    "wgpu allocator  {:.2} MiB used / {:.2} MiB reserved",
                    mib(allocator.allocated_bytes),
                    mib(allocator.reserved_bytes)
                ));
                ui.weak(format!(
                    "{} allocations in {} blocks",
                    allocator.allocations, allocator.blocks
                ));
            } else {
                ui.weak("wgpu allocator totals unavailable");
            }
            if let Some(budget) = &report.process_budget {
                ui.label(match budget.source {
                    BudgetSource::Dxgi => "DXGI process budget",
                    BudgetSource::VulkanMemoryBudget => "Vulkan process budget estimate",
                });
                for pool in &budget.pools {
                    let segment = if pool.device_local {
                        "Device-local"
                    } else {
                        "Non-local"
                    };
                    let name = pool.heap.map_or_else(
                        || segment.to_owned(),
                        |index| format!("Heap {index} · {segment}"),
                    );
                    ui.label(format!(
                        "{name}  {:.2} / {:.2} MiB",
                        mib(pool.usage_bytes),
                        mib(pool.budget_bytes)
                    ));
                }
            } else {
                ui.weak("Driver process budget unavailable");
            }
        });
    }
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}
