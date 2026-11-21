#![cfg(feature = "buffer-bench")]
#![forbid(unsafe_code)]

use anyhow::Result;
use zeph_rhi::{BufferCopy, BufferDesc, BufferDevice, BufferRole, BufferSlots};

#[test]
#[ignore = "requires a wgpu adapter"]
fn wgpu_buffer_round_trip_and_rejection() -> Result<()> {
    let mut device = zeph_rhi_wgpu::WgpuBufferDevice::new(true)?;
    exercise(&mut device)
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[test]
#[ignore = "requires a native Vulkan adapter"]
fn ash_buffer_round_trip_and_rejection() -> Result<()> {
    let validation = std::env::var_os("ZEPH_TEST_VULKAN_NO_VALIDATION").is_none();
    let mut device = zeph_rhi_vulkan::VulkanBufferDevice::new(validation)?;
    exercise(&mut device)
}

fn exercise(device: &mut dyn BufferDevice) -> Result<()> {
    let desc = |role| BufferDesc { size: 12, role };
    for size in [0, 3, BufferDesc::MAX_SIZE + 4] {
        assert!(
            device
                .create_buffer(BufferDesc {
                    size,
                    role: BufferRole::Upload
                })
                .is_err()
        );
    }

    let upload = device.create_buffer(desc(BufferRole::Upload))?;
    let gpu = device.create_buffer(desc(BufferRole::Device))?;
    let spare = device.create_buffer(desc(BufferRole::Device))?;
    let readback = device.create_buffer(desc(BufferRole::Readback))?;
    let small = device.create_buffer(BufferDesc {
        size: 4,
        role: BufferRole::Readback,
    })?;
    let mut other = BufferSlots::default();
    other.insert(desc(BufferRole::Upload), ());
    let foreign = other.insert(desc(BufferRole::Device), ());
    let copy = |source, destination| BufferCopy {
        source,
        destination,
    };
    let stage = copy(upload, gpu);
    let downloaded = copy(gpu, readback);

    device.submit_copies(&[])?;
    assert!(device.read_buffer(readback).is_err());
    assert!(device.write_upload(upload, &[11; 4]).is_err());
    assert!(device.submit_copies(&[stage]).is_err());
    let first = *b"initial data";
    let second = *b"next upload!";
    device.write_upload(upload, &first)?;
    device.submit_copies(&[stage, downloaded])?;
    assert_eq!(device.read_buffer(readback)?, first);

    device.write_upload(upload, &second)?;
    for invalid in [
        copy(gpu, small),
        copy(gpu, foreign),
        copy(gpu, gpu),
        copy(gpu, upload),
        copy(readback, gpu),
    ] {
        assert!(device.submit_copies(&[stage, invalid]).is_err());
        device.submit_copies(&[downloaded])?;
        assert_eq!(device.read_buffer(readback)?, first);
    }

    device.submit_copies(&[stage, copy(gpu, spare), copy(spare, gpu), downloaded])?;
    assert_eq!(device.read_buffer(readback)?, second);
    device.destroy_buffer(gpu)?;
    assert!(device.destroy_buffer(gpu).is_err());
    let reused = device.create_buffer(desc(BufferRole::Device))?;
    assert!(device.submit_copies(&[stage]).is_err());
    assert!(device.submit_copies(&[copy(reused, readback)]).is_err());
    device.submit_copies(&[copy(upload, reused)])?;
    device.submit_copies(&[copy(reused, readback)])?;
    assert_eq!(device.read_buffer(readback)?, second);

    let short_upload = device.create_buffer(BufferDesc {
        size: 4,
        role: BufferRole::Upload,
    })?;
    let short_copy = copy(short_upload, small);
    for bytes in [*b"four", *b"byte"] {
        device.write_upload(short_upload, &bytes)?;
        device.submit_copies(&[short_copy])?;
        assert_eq!(device.read_buffer(small)?, bytes);
    }
    for handle in [reused, spare, short_upload, upload, readback, small] {
        device.destroy_buffer(handle)?;
    }
    println!(
        "Verified ordered copies, remaps and rejected batches on {}",
        device.adapter_name()
    );
    Ok(())
}
