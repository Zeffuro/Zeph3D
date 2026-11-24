use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct GpuMemoryReport {
    pub adapter: String,
    pub backend: &'static str,
    pub allocator: Option<AllocatorMemory>,
    pub process_budget: Option<MemoryBudget>,
}

#[derive(Debug, Serialize)]
pub struct AllocatorMemory {
    pub allocated_bytes: u64,
    pub reserved_bytes: u64,
    pub allocations: usize,
    pub blocks: usize,
}

#[derive(Debug, Serialize)]
pub struct MemoryBudget {
    pub source: BudgetSource,
    pub pools: Vec<MemoryPool>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetSource {
    Dxgi,
    VulkanMemoryBudget,
}

#[derive(Debug, Serialize)]
pub struct MemoryPool {
    pub heap: Option<usize>,
    pub device_local: bool,
    pub usage_bytes: u64,
    pub budget_bytes: u64,
}

impl GpuMemoryReport {
    /// Samples the device and the adapter that created it without submitting GPU work.
    pub fn capture(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Self {
        let info = adapter.get_info();
        let allocator = device
            .generate_allocator_report()
            .map(|report| AllocatorMemory {
                allocated_bytes: report.total_allocated_bytes,
                reserved_bytes: report.total_reserved_bytes,
                allocations: report.allocations.len(),
                blocks: report.blocks.len(),
            });
        let process_budget = match info.backend {
            #[cfg(windows)]
            wgpu::Backend::Dx12 => dxgi(adapter),
            #[cfg(any(windows, target_os = "linux"))]
            wgpu::Backend::Vulkan => vulkan(device),
            _ => None,
        };
        Self {
            adapter: info.name,
            backend: info.backend.to_str(),
            allocator,
            process_budget,
        }
    }
}

#[cfg(windows)]
fn dxgi(adapter: &wgpu::Adapter) -> Option<MemoryBudget> {
    use windows::Win32::Graphics::Dxgi::{
        DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
    };

    // The guard keeps the adapter alive for the read-only DXGI queries.
    let adapter = unsafe { adapter.as_hal::<wgpu::hal::api::Dx12>() }?;
    let pools: Vec<_> = [
        (DXGI_MEMORY_SEGMENT_GROUP_LOCAL, true),
        (DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, false),
    ]
    .into_iter()
    .filter_map(|(group, device_local)| {
        let info = adapter.raw_adapter().query_video_memory_info(group).ok()?;
        Some(MemoryPool {
            heap: None,
            device_local,
            usage_bytes: info.CurrentUsage,
            budget_bytes: info.Budget,
        })
    })
    .collect();
    (!pools.is_empty()).then_some(MemoryBudget {
        source: BudgetSource::Dxgi,
        pools,
    })
}

#[cfg(any(windows, target_os = "linux"))]
fn vulkan(device: &wgpu::Device) -> Option<MemoryBudget> {
    use ash::{ext, khr, vk};

    // The borrowed handles stay live for the physical-device query.
    let device = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }?;
    if !device
        .enabled_device_extensions()
        .contains(&ext::memory_budget::NAME)
    {
        return None;
    }
    let physical = device.raw_physical_device();
    let shared = device.shared_instance();
    let instance = shared.raw_instance();
    let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
    let mut properties = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
    if shared.instance_api_version() >= vk::API_VERSION_1_1 {
        unsafe { instance.get_physical_device_memory_properties2(physical, &mut properties) };
    } else if shared
        .extensions()
        .contains(&khr::get_physical_device_properties2::NAME)
    {
        let extension =
            khr::get_physical_device_properties2::Instance::new(shared.entry(), instance);
        unsafe { extension.get_physical_device_memory_properties2(physical, &mut properties) };
    } else {
        return None;
    }
    let properties = properties.memory_properties;
    let pools: Vec<_> = properties.memory_heaps[..properties.memory_heap_count as usize]
        .iter()
        .enumerate()
        .filter(|(index, _)| budget.heap_budget[*index] != 0)
        .map(|(index, heap)| MemoryPool {
            heap: Some(index),
            device_local: heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL),
            usage_bytes: budget.heap_usage[index],
            budget_bytes: budget.heap_budget[index],
        })
        .collect();
    (!pools.is_empty()).then_some(MemoryBudget {
        source: BudgetSource::VulkanMemoryBudget,
        pools,
    })
}

#[cfg(test)]
mod tests {
    use anyhow::Result;
    use zeph_rhi::Extent;

    use super::*;
    use crate::{NATIVE_GPU_TEST, WgpuOffscreen};

    #[test]
    #[ignore = "requires a native wgpu adapter"]
    fn native_gpu_memory_snapshot_tracks_allocator_and_driver_scopes() -> Result<()> {
        let _gpu = NATIVE_GPU_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let renderer = WgpuOffscreen::new(
            Extent {
                width: 32,
                height: 32,
            },
            cfg!(windows),
        )?;
        let render = &renderer.render;
        let (adapter, device) = (&render.adapter, &render.device);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let before = GpuMemoryReport::capture(adapter, device);
        let size = 8 * 1024 * 1024;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("GPU memory diagnostics probe"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let after = GpuMemoryReport::capture(adapter, device);
        assert_eq!(before.backend, after.backend);
        if let (Some(before), Some(after)) = (&before.allocator, &after.allocator) {
            assert!(after.allocated_bytes >= before.allocated_bytes + size);
            assert!(after.reserved_bytes >= after.allocated_bytes);
            assert!(after.allocations > before.allocations);
        }
        if let Some(budget) = &after.process_budget {
            assert!(!budget.pools.is_empty());
            assert!(budget.pools.iter().any(|pool| pool.budget_bytes > 0));
        }
        drop(buffer);
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let released = GpuMemoryReport::capture(adapter, device);
        if let (Some(after), Some(released)) = (&after.allocator, &released.allocator) {
            assert!(released.allocated_bytes + size <= after.allocated_bytes);
        }
        println!("before {before:?}\nafter {after:?}\nreleased {released:?}");
        Ok(())
    }
}
