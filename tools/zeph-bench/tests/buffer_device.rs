#![cfg(feature = "buffer-bench")]
#![forbid(unsafe_code)]

use anyhow::Result;
use zeph_rhi::{
    BufferCopy, BufferCopyBatch, BufferCopyRegion, BufferDesc, BufferDevice, BufferRole,
    BufferSlots, BufferSubmissions,
};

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
    exercise_ranges(device)?;
    exercise_submissions(device)?;
    println!(
        "Verified whole and partial copies, remaps and rejected batches on {}",
        device.adapter_name()
    );
    Ok(())
}

fn exercise_submissions(device: &mut dyn BufferDevice) -> Result<()> {
    let desc = |role| BufferDesc { size: 12, role };
    let upload = device.create_buffer(desc(BufferRole::Upload))?;
    let unrelated = device.create_buffer(desc(BufferRole::Upload))?;
    let gpu = device.create_buffer(desc(BufferRole::Device))?;
    let readback = device.create_buffer(desc(BufferRole::Readback))?;
    let stage = BufferCopyRegion {
        source: upload,
        source_offset: 4,
        destination: gpu,
        destination_offset: 0,
        size: 4,
    };
    let download = BufferCopyRegion {
        source: gpu,
        source_offset: 0,
        destination: readback,
        destination_offset: 4,
        size: 4,
    };

    assert!(device.enqueue_copies(BufferCopyBatch::Whole(&[])).is_err());
    device.write_upload_range(upload, 4, b"zeph")?;
    let first = device.enqueue_copies(BufferCopyBatch::Regions(&[stage]))?;
    let second = device.enqueue_copies(BufferCopyBatch::Regions(&[download]))?;
    let premature = BufferCopyRegion {
        size: 8,
        ..download
    };
    let unrelated_write = BufferCopyRegion {
        destination_offset: 8,
        ..stage
    };
    assert!(
        device
            .enqueue_copies(BufferCopyBatch::Regions(&[unrelated_write, premature]))
            .is_err()
    );
    assert!(
        device
            .enqueue_copies(BufferCopyBatch::Regions(&[BufferCopyRegion {
                source_offset: 8,
                ..download
            }]))
            .is_err()
    );
    assert!(device.write_upload_range(upload, 4, b"busy").is_err());
    assert!(device.read_buffer_range(readback, 4, 4).is_err());
    assert!(device.destroy_buffer(gpu).is_err());
    device.write_upload(unrelated, b"independent!")?;
    device.destroy_buffer(unrelated)?;

    let mut foreign_queue = BufferSubmissions::default();
    foreign_queue.reserve()?;
    let foreign = foreign_queue.push((), Vec::new());
    assert!(device.poll_submission(foreign).is_err());
    assert!(device.wait_submission(foreign).is_err());
    if !device.poll_submission(second)? {
        device.wait_submission(second)?;
    }
    assert!(device.poll_submission(first)?);
    assert!(device.poll_submission(second)?);
    assert_eq!(device.read_buffer_range(readback, 4, 4)?, b"zeph");
    assert!(device.read_buffer(readback).is_err());

    device.write_upload(upload, b"second batch")?;
    let copy = BufferCopy {
        source: upload,
        destination: gpu,
    };
    let tickets = (0..8)
        .map(|_| device.enqueue_copies(BufferCopyBatch::Whole(&[copy])))
        .collect::<Result<Vec<_>>>()?;
    assert!(
        device
            .enqueue_copies(BufferCopyBatch::Whole(&[copy]))
            .is_err()
    );
    device.wait_submission(tickets[3])?;
    assert!(device.poll_submission(tickets[0])?);
    assert!(device.destroy_buffer(upload).is_err());
    let latest = device.enqueue_copies(BufferCopyBatch::Whole(&[copy]))?;
    let read = BufferCopy {
        source: gpu,
        destination: readback,
    };
    device.submit_copies(&[read])?;
    assert!(device.poll_submission(latest)?);
    assert_eq!(device.read_buffer(readback)?, b"second batch");
    device.destroy_buffer(readback)?;

    // Let device teardown release the last in-flight copy and its resources.
    let _outstanding = device.enqueue_copies(BufferCopyBatch::Whole(&[copy]))?;
    Ok(())
}

fn exercise_ranges(device: &mut dyn BufferDevice) -> Result<()> {
    let upload = device.create_buffer(BufferDesc {
        size: 20,
        role: BufferRole::Upload,
    })?;
    let gpu = device.create_buffer(BufferDesc {
        size: 16,
        role: BufferRole::Device,
    })?;
    let readback = device.create_buffer(BufferDesc {
        size: 24,
        role: BufferRole::Readback,
    })?;
    let stage = |source_offset, destination_offset, size| BufferCopyRegion {
        source: upload,
        source_offset,
        destination: gpu,
        destination_offset,
        size,
    };
    let download = |source_offset, destination_offset, size| BufferCopyRegion {
        source: gpu,
        source_offset,
        destination: readback,
        destination_offset,
        size,
    };
    device.submit_copy_regions(&[])?;
    for (offset, bytes) in [(0, b"abcd"), (4, b"efgh"), (12, b"mnop")] {
        device.write_upload_range(upload, offset, bytes)?;
    }

    assert!(device.write_upload_range(upload, 2, b"oops").is_err());
    assert!(device.write_upload_range(upload, 16, b"").is_err());
    assert!(device.write_upload_range(upload, 20, b"oops").is_err());
    assert!(device.write_upload_range(gpu, 0, b"oops").is_err());
    assert!(device.submit_copy_regions(&[stage(0, 0, 12)]).is_err());
    device.submit_copy_regions(&[stage(4, 4, 4)])?;

    assert!(
        device
            .submit_copy_regions(&[stage(0, 0, 4), download(0, 4, 12)])
            .is_err()
    );
    assert!(device.submit_copy_regions(&[download(0, 4, 4)]).is_err());
    assert!(device.read_buffer_range(readback, 4, 4).is_err());
    device.submit_copy_regions(&[stage(0, 0, 4), stage(12, 8, 4), download(0, 4, 12)])?;
    assert_eq!(device.read_buffer_range(readback, 4, 12)?, b"abcdefghmnop");
    assert_eq!(device.read_buffer_range(readback, 12, 4)?, b"mnop");
    assert!(device.read_buffer(readback).is_err());
    assert!(device.read_buffer_range(readback, 0, 8).is_err());
    assert!(device.read_buffer_range(readback, 4, 0).is_err());
    assert!(device.read_buffer_range(readback, 6, 4).is_err());

    device.write_upload_range(upload, 4, b"wxyz")?;
    for invalid in [
        download(0, 4, 0),
        download(0, 2, 4),
        download(0, 4, 6),
        download(0, 24, 4),
        download(usize::MAX - 3, 0, 8),
        BufferCopyRegion {
            destination: gpu,
            ..download(0, 8, 4)
        },
    ] {
        assert!(
            device
                .submit_copy_regions(&[stage(0, 0, 8), download(0, 4, 12), invalid])
                .is_err()
        );
        device.submit_copy_regions(&[download(0, 4, 12)])?;
        assert_eq!(device.read_buffer_range(readback, 4, 12)?, b"abcdefghmnop");
    }
    device.submit_copy_regions(&[
        stage(0, 0, 8),
        download(0, 4, 12),
        download(8, 0, 4),
        download(0, 16, 8),
    ])?;
    assert_eq!(device.read_buffer(readback)?, b"mnopabcdwxyzmnopabcdwxyz");
    for handle in [upload, gpu, readback] {
        device.destroy_buffer(handle)?;
    }
    Ok(())
}
