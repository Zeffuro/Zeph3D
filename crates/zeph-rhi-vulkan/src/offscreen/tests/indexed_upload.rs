use zeph_rhi::{
    AuthoredVertexStream, ResidentVisibilityInstances, VisibilityFrame, VisibilityInstance,
    VisibilityMaterialVertex, VisibilityMesh, VisibilityView,
};

use super::*;

#[test]
#[ignore = "requires a native Vulkan adapter and the validation layer on Windows"]
fn native_indexed_upload_patches_retained_mesh_and_rebuilds_changed_layout() -> Result<()> {
    let mut target = VulkanOffscreen::new_with_options(
        Extent {
            width: 96,
            height: 48,
        },
        Options {
            validation: cfg!(target_os = "windows") || std::env::var_os("VK_LAYER_PATH").is_some(),
            ..Options::default()
        },
    )?;
    let white = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [255; 4])?;
    let triangle = |color, height| {
        [[-0.8, -0.6], [0.8, -0.6], [0.0, height]].map(|[x, y]| VisibilityMaterialVertex {
            position: [x, y, 0.0],
            color,
            normal_roughness: [0.0, 0.0, 1.0, 1.0],
            tangent: [1.0, 0.0, 0.0, 1.0],
            surface: [0.0, 0.0, 0.5, 0.0],
            ..Default::default()
        })
    };
    let original = triangle([0.85, 0.18, 0.1, 0.8], 0.8);
    let edit = triangle([0.11, 0.82, 0.36, 0.8], 0.4);
    let indices: Vec<_> = (0..12).collect();
    let groups = vec![vec![3]; 4];
    let rest = VisibilityMesh::new_authored(original.repeat(4), indices.clone(), groups.clone())?;
    let mut vertices = AuthoredVertexStream::default();
    for keep in [0..3, 6..9] {
        vertices.append_from_mesh(&rest, keep)?;
        for vertex in edit {
            vertices.push(vertex)?;
        }
    }
    let posed = rest.with_authored_vertices(vertices)?;
    let authored = VisibilityMesh::new_authored(
        [original, edit, original, edit].concat(),
        indices.clone(),
        groups.clone(),
    )?;
    let residents = ResidentVisibilityInstances::new_authored_groups(
        [-0.75, -0.25, 0.25, 0.75]
            .into_iter()
            .map(|x| {
                vec![VisibilityInstance {
                    center_half_size: [x, 0.0, 0.5, 0.26],
                    color: [1.0; 4],
                }]
            })
            .collect(),
    )?;
    let draws = std::array::from_fn::<_, 4, _>(|index| Draw {
        first_vertex: index as u32 * 3,
        vertex_count: 3,
        alpha: if index == 1 {
            AlphaMode::Blend
        } else {
            AlphaMode::Opaque
        },
        texture: Some(DrawTexture::DetailedMaterial {
            base_color: white,
            metallic_roughness: white,
            normal: white,
            occlusion: white,
            emissive: white,
            samplers: Default::default(),
            separate_uvs: true,
        }),
    });
    let view = VisibilityView::new(std::array::from_fn(|i| {
        std::array::from_fn(|j| f32::from(i == j))
    }))?;
    let render = |target: &mut VulkanOffscreen, mesh: &VisibilityMesh| {
        target.draw_rgba8(Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &draws,
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: Some(VisibilityFrame::with_mesh(view, mesh, &residents)),
        })
    };

    let stride = size_of::<VisibilityMaterialVertex>();
    let full_size = 12 * (stride + size_of::<u32>());
    let initial = render(&mut target, &rest)?;
    assert_eq!(target.indexed_mesh_upload_bytes(), full_size);
    let partial = render(&mut target, &posed)?;
    assert_eq!(target.indexed_mesh_upload_bytes(), 6 * stride);
    assert_ne!(partial, initial);
    assert_eq!(render(&mut target, &posed)?, partial);
    assert_eq!(target.indexed_mesh_upload_bytes(), 0);

    let mut vertices = AuthoredVertexStream::default();
    vertices.append_from_mesh(&posed, 0..12)?;
    vertices.push(original[0])?;
    let resized =
        VisibilityMesh::from_authored_stream_reusing_indices(vertices, &posed, groups.clone())?;
    assert_eq!(render(&mut target, &resized)?, partial);
    assert_eq!(target.indexed_mesh_upload_bytes(), full_size + stride);
    assert_eq!(render(&mut target, &authored)?, partial);
    assert_eq!(target.indexed_mesh_upload_bytes(), full_size);

    let mut vertices = AuthoredVertexStream::default();
    vertices.append_from_mesh(&authored, 0..9)?;
    for vertex in original {
        vertices.push(vertex)?;
    }
    let vertex_edit = authored.with_authored_vertices(vertices)?;
    let replacement = [6, 7, 7];
    let changed = vertex_edit.with_authored_triangle_updates([(6..9, replacement.as_slice())])?;
    assert!(changed.authored_vertex_copies(&authored).is_some());
    let redrawn = render(&mut target, &changed)?;
    assert_eq!(target.indexed_mesh_upload_bytes(), full_size);
    assert_ne!(redrawn, partial);
    let mut indices = indices;
    indices[6..9].copy_from_slice(&replacement);
    let control = VisibilityMesh::new_authored(
        [original, edit, original, original].concat(),
        indices,
        groups,
    )?;
    assert_eq!(render(&mut target, &control)?, redrawn);
    Ok(())
}
