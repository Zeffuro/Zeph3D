use std::{sync::mpsc, time::Duration};

use zeph_rhi::AuthoredVertexStream;

use super::*;

fn vertex(x: f32) -> VisibilityMaterialVertex {
    VisibilityMaterialVertex {
        position: [x, 0.0, 0.0],
        color: [1.0; 4],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        ..Default::default()
    }
}

fn mesh_vertices(mesh: &VisibilityMesh) -> &[u8] {
    bytemuck::cast_slice(mesh.material_vertices().unwrap())
}

fn packed_bytes(mesh: &VisibilityMesh) -> Vec<u8> {
    [mesh_vertices(mesh), mesh.index_bytes()].concat()
}

#[test]
fn authored_mesh_patch_updates_changed_vertices_and_index_bytes() -> Result<()> {
    let vertices: Vec<_> = (0..6).map(|i| vertex(i as f32 * 0.1)).collect();
    let indices = vec![0, 1, 2, 3, 4, 5];
    let original = VisibilityMesh::new_authored(vertices, indices, vec![vec![3], vec![3]])?;
    let layout =
        MeshUploadLayout::new(mesh_vertices(&original).len(), original.index_bytes().len())?;
    let mut stream = AuthoredVertexStream::default();
    stream.append_from_mesh(&original, 0..2)?;
    stream.push(vertex(-0.2))?;
    stream.append_from_mesh(&original, 3..6)?;
    let changed = VisibilityMesh::from_authored_stream(
        stream,
        vec![0, 2, 1, 3, 4, 5],
        vec![vec![3], vec![3]],
    )?;
    let writes = authored_mesh_writes(layout, &original, &changed).context("resident writes")?;
    let stride = size_of::<VisibilityMaterialVertex>();
    let shape: Vec<_> = writes
        .iter()
        .map(|(offset, data)| (*offset, data.len()))
        .collect();
    assert_eq!(
        shape,
        [(2 * stride, stride), (6 * stride, 6 * size_of::<u32>())]
    );
    let mut actual = packed_bytes(&original);
    for (offset, bytes) in writes {
        actual[offset..offset + bytes.len()].copy_from_slice(bytes);
    }
    assert_eq!(actual, packed_bytes(&changed));
    Ok(())
}

#[test]
fn authored_mesh_patch_requires_cached_source_and_compatible_layout() -> Result<()> {
    let create = || {
        VisibilityMesh::new_authored(
            vec![vertex(0.0), vertex(0.1), vertex(0.2)],
            vec![0, 1, 2],
            vec![vec![3]],
        )
    };
    let original = create()?;
    let unrelated = create()?;
    let layout =
        MeshUploadLayout::new(mesh_vertices(&original).len(), original.index_bytes().len())?;
    let mut stream = AuthoredVertexStream::default();
    stream.append_from_mesh(&original, 0..3)?;
    let identical = VisibilityMesh::from_authored_stream(stream, vec![0, 1, 2], vec![vec![3]])?;
    assert!(
        authored_mesh_writes(layout, &original, &identical)
            .unwrap()
            .is_empty()
    );
    assert!(authored_mesh_writes(layout, &unrelated, &identical).is_none());
    assert!(authored_mesh_writes(layout, &original, &unrelated).is_none());

    let mut stream = AuthoredVertexStream::default();
    stream.append_from_mesh(&original, 0..3)?;
    stream.push(vertex(0.3))?;
    let larger = VisibilityMesh::from_authored_stream(stream, vec![0, 1, 3], vec![vec![3]])?;
    assert!(authored_mesh_writes(layout, &original, &larger).is_none());
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_authored_mesh_resize_copies_reordered_vertices_and_uploads_rebased_indices() -> Result<()>
{
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let original = VisibilityMesh::new_authored(
        (0..20_000).map(|i| vertex(i as f32 / 20_000.0)).collect(),
        vec![0, 8000, 19_999],
        vec![vec![3]],
    )?;
    let build = |previous: &VisibilityMesh| {
        let mut stream = AuthoredVertexStream::default();
        stream.append_from_mesh(previous, 0..8000)?;
        stream.push(vertex(-1.0))?;
        stream.append_from_mesh(previous, 9000..20_000)?;
        stream.append_from_mesh(previous, 8000..9000)?;
        VisibilityMesh::from_authored_stream(
            stream,
            vec![0, 19_001, 19_000, 0, 8000, 1],
            vec![vec![6]],
        )
    };
    let mut visibility = Visibility::default();
    visibility.prepare_mesh(&device, &queue, Some(&original), true)?;
    let changed = build(&original)?;
    visibility.prepare_mesh(&device, &queue, Some(&changed), true)?;
    assert_eq!(visibility.mesh_upload_bytes, MATERIAL_VERTEX_BYTES + 24);
    assert_eq!(visibility.mesh_copy_bytes, 20_000 * MATERIAL_VERTEX_BYTES);
    assert_mesh_readback(&device, &queue, &visibility, &changed)?;
    visibility.prepare_mesh(&device, &queue, Some(&changed), true)?;
    assert_eq!(
        (visibility.mesh_upload_bytes, visibility.mesh_copy_bytes),
        (0, 0)
    );

    let mut stream = AuthoredVertexStream::default();
    stream.append_from_mesh(&changed, 0..8000)?;
    stream.append_from_mesh(&changed, 19_001..20_001)?;
    stream.append_from_mesh(&changed, 8001..19_001)?;
    let restored =
        VisibilityMesh::from_authored_stream_reusing_indices(stream, &original, vec![vec![3]])?;
    visibility.prepare_mesh(&device, &queue, Some(&restored), true)?;
    assert_eq!(visibility.mesh_upload_bytes, 12);
    assert_eq!(visibility.mesh_copy_bytes, 20_000 * MATERIAL_VERTEX_BYTES);
    assert_mesh_readback(&device, &queue, &visibility, &original)?;

    let changed_again = build(&restored)?;
    visibility.prepare_mesh(&device, &queue, Some(&changed_again), true)?;
    assert_eq!(visibility.mesh_upload_bytes, MATERIAL_VERTEX_BYTES + 24);
    assert_mesh_readback(&device, &queue, &visibility, &changed)?;
    println!(
        "{:?}: packed geometry matches through grow, shrink, and grow",
        adapter.get_info().backend
    );
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_compact_vertices_restore_full_stride_for_standard_and_resident_edits() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instance =
        crate::new_instance(wgpu::InstanceDescriptor::new_without_display_handle(), true)?;
    let adapter = crate::request_adapter(&instance, None)?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut visibility = Visibility {
        compact_vertices: true,
        ..Default::default()
    };
    let original = VisibilityMesh::new_authored(
        (0..20_000).map(|i| vertex(i as f32 / 20_000.0)).collect(),
        vec![0, 8000, 19_999],
        vec![vec![3]],
    )?;
    let mut compact = Vec::new();
    let vertices = original.material_vertices().unwrap();
    MaterialPacking::select(&[vertices]).encode(vertices, &mut compact);
    assert_eq!(compact.len(), 20_000 * 84);
    compact.extend_from_slice(original.index_bytes());
    for hdr in [true, false, true] {
        visibility.prepare_mesh(&device, &queue, Some(&original), hdr)?;
        if hdr {
            assert_eq!(visibility.mesh_upload_bytes, compact.len());
            assert_buffer_readback(&device, &queue, &visibility, &compact)?;
        } else {
            assert_mesh_readback(&device, &queue, &visibility, &original)?;
        }
        visibility.prepare_mesh(&device, &queue, Some(&original), hdr)?;
        assert_eq!(visibility.mesh_upload_bytes, 0);
    }

    visibility.prepare_shadow_vertices(&device, &queue, false, || Some("1".into()))?;
    assert_eq!(visibility.mesh_upload_bytes, 20_000 * 32);
    let shadow_buffer = |visibility: &Visibility| match &visibility.mesh.as_ref().unwrap().1.shadow
    {
        depth::ShadowVertices::Compact(buffer) => Some(buffer.clone()),
        _ => None,
    };
    let initial = shadow_buffer(&visibility).unwrap();
    visibility.prepare_mesh(&device, &queue, Some(&original), true)?;
    visibility.prepare_shadow_vertices(&device, &queue, false, || unreachable!())?;
    assert_eq!(shadow_buffer(&visibility).as_ref(), Some(&initial));
    assert_eq!(visibility.mesh_upload_bytes, 0);

    let mut stream = AuthoredVertexStream::default();
    stream.append_from_mesh(&original, 0..20_000)?;
    stream.push(vertex(-1.0))?;
    let larger =
        VisibilityMesh::from_authored_stream(stream, vec![0, 8000, 20_000], vec![vec![3]])?;
    visibility.prepare_mesh(&device, &queue, Some(&larger), true)?;
    assert_eq!(visibility.mesh_copy_bytes, 0);
    visibility.prepare_shadow_vertices(&device, &queue, false, || unreachable!())?;
    assert!(shadow_buffer(&visibility).is_none());
    assert_mesh_readback(&device, &queue, &visibility, &larger)?;
    let mut stream = AuthoredVertexStream::default();
    stream.append_from_mesh(&larger, 0..20_000)?;
    stream.push(vertex(-0.4))?;
    let edited =
        VisibilityMesh::from_authored_stream(stream, vec![0, 8000, 20_000], vec![vec![3]])?;
    visibility.prepare_mesh(&device, &queue, Some(&edited), true)?;
    assert_eq!(visibility.mesh_upload_bytes, MATERIAL_VERTEX_BYTES);
    visibility.prepare_shadow_vertices(&device, &queue, false, || unreachable!())?;
    assert!(shadow_buffer(&visibility).is_none());
    assert_mesh_readback(&device, &queue, &visibility, &edited)
}

fn assert_mesh_readback(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    visibility: &Visibility,
    expected: &VisibilityMesh,
) -> Result<()> {
    assert_buffer_readback(device, queue, visibility, &packed_bytes(expected))
}

fn assert_buffer_readback(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    visibility: &Visibility,
    bytes: &[u8],
) -> Result<()> {
    let source = &visibility.mesh.as_ref().unwrap().1.mesh;
    assert_eq!(source.size(), bytes.len() as u64);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Resized mesh readback"),
        size: bytes.len() as u64,
        usage: Usage::COPY_DST | Usage::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(source, 0, &readback, 0, bytes.len() as u64);
    let submission = queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    let (sender, receiver) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device.poll(wgpu::PollType::Wait {
        submission_index: Some(submission),
        timeout: Some(Duration::from_secs(5)),
    })?;
    receiver.try_recv()??;
    assert!(slice.get_mapped_range().as_ref() == bytes);
    readback.unmap();
    Ok(())
}
