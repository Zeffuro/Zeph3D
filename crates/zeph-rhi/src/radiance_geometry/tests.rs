use bytemuck::Zeroable;

use super::*;
use crate::{
    Extent, LightingFrame, LightingUniforms, LightingVertex, MaterialDetailVertex,
    MaterialUvVertex, TextureSlots, Vertex, VisibilityFrame, VisibilityInstance, VisibilityLod,
    VisibilityMaterialVertex, VisibilityView,
};

fn hdr(vertices: &[LightingVertex]) -> Frame<'_> {
    let mut uniforms = LightingUniforms::zeroed();
    uniforms.camera_matrix = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    uniforms.sun[2] = 1.0;
    Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            radiance_3d: None,
            material_decals: None,
            vertices,
            uniforms,
            environment: None,
        }),
        visibility: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
    }
}

fn view(frame: Frame<'_>) -> Result<VisibilityView> {
    VisibilityView::new(frame.lighting.unwrap().uniforms.camera_matrix)
}

fn textured(slots: &mut TextureSlots<()>) -> DrawTexture {
    DrawTexture::DetailedMaterial {
        base_color: slots.insert(()),
        metallic_roughness: slots.insert(()),
        normal: slots.insert(()),
        occlusion: slots.insert(()),
        emissive: slots.insert(()),
        samplers: Default::default(),
        separate_uvs: true,
    }
}

fn draw(first_vertex: u32, texture: Option<DrawTexture>, alpha: AlphaMode) -> Draw {
    Draw {
        first_vertex,
        vertex_count: 3,
        texture,
        alpha,
    }
}

fn resident(x: f32) -> VisibilityInstance {
    VisibilityInstance {
        center_half_size: [x, 2.0, 3.0, 2.0],
        color: [0.5, 0.25, 1.0, 0.5],
    }
}

fn mesh_vertex(position: [f32; 3], side: f32) -> VisibilityMaterialVertex {
    VisibilityMaterialVertex {
        position,
        color: [0.5, 1.0, 0.25, 0.5],
        uv: [0.125, 0.75],
        normal_roughness: [0.0, 0.0, 1.0, 1.5],
        emissive_occlusion: [0.25, 0.5, 0.75, 0.0],
        surface: [0.0, 1.0, 0.5, side],
        ..Default::default()
    }
}

#[test]
fn authored_indexed_ranges_follow_draw_and_active_resident_order() -> Result<()> {
    let mut slots = TextureSlots::default();
    let texture = textured(&mut slots);
    let solid = DrawTexture::SolidMaterial {
        white: slots.insert(()),
    };
    let mut vertices = [
        mesh_vertex([0.0, 0.0, 0.0], 0.0),
        mesh_vertex([1.0, 0.0, 0.0], 1.0),
        mesh_vertex([0.0, 1.0, 0.0], 2.0),
    ];
    vertices[0].emissive_occlusion = [1.0, 0.0, 0.0, 0.0];
    let mesh = VisibilityMesh::new_authored(
        vertices.to_vec(),
        vec![1, 2, 0, 2, 0, 1, 0, 1, 2],
        vec![vec![3, 3], vec![3]],
    )?;
    let residents = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![
            vec![resident(10.0), resident(20.0), resident(30.0)],
            vec![resident(40.0)],
        ],
        [1],
    )?
    .with_inactive_slots(&[1])?;
    let draws = [
        draw(0, Some(texture), AlphaMode::Coverage),
        draw(3, Some(texture), AlphaMode::Blend),
        draw(6, Some(solid), AlphaMode::Opaque),
    ];
    let mut frame = hdr(&[]);
    frame.visibility = Some(VisibilityFrame::with_mesh(view(frame)?, &mesh, &residents));
    frame.draws = &draws;

    let triangles = collect(frame, 5)?;
    assert_eq!(triangles.len(), 5);
    assert_eq!(
        triangles
            .iter()
            .map(|t| t.vertices[0].position)
            .collect::<Vec<_>>(),
        [
            [12.0, 2.0, 3.0],
            [32.0, 2.0, 3.0],
            [10.0, 4.0, 3.0],
            [30.0, 4.0, 3.0],
            [40.0, 2.0, 3.0],
        ]
    );
    assert_eq!(triangles[0].material, Some(texture));
    assert_eq!(triangles[0].alpha, AlphaMode::Coverage);
    assert!(!triangles[0].double_sided);
    assert!(triangles[2].double_sided);
    assert_eq!(triangles[2].alpha, AlphaMode::Blend);
    assert_eq!(triangles[4].material, Some(solid));
    assert_eq!(triangles[4].vertices[0].emissive, [1.0, 0.0, 0.0]);
    assert_eq!(
        triangles[0].vertices[2],
        RadianceVertex {
            position: [10.0, 2.0, 3.0],
            normal: [0.0, 0.0, 1.0],
            color: [0.25, 0.25, 0.25, 0.25],
            emissive: [0.25, 0.5, 0.75],
            uv: [0.125, 0.75],
        }
    );
    assert!(
        collect(frame, 4)
            .unwrap_err()
            .to_string()
            .contains("4-triangle budget")
    );
    Ok(())
}

#[test]
fn sixteen_bit_mesh_uses_base_world_geometry_with_detail_levels_present() -> Result<()> {
    let vertices = vec![
        mesh_vertex([0.0, 0.0, 0.0], 0.0),
        mesh_vertex([1.0, 0.0, 0.0], 0.0),
        mesh_vertex([0.0, 1.0, 0.0], 0.0),
    ];
    let detail = VisibilityMesh::new_textured(vertices.clone(), vec![0, 1, 2])?;
    let mesh = VisibilityMesh::new_textured(vertices, vec![0, 1, 2, 1, 2, 0])?.with_lods(
        vec![6],
        vec![VisibilityLod {
            mesh: detail,
            draw_counts: vec![3],
            error: 1.0,
        }],
    )?;
    let residents = ResidentVisibilityInstances::new(vec![resident(10.0)])?;
    let draws = [Draw {
        vertex_count: 6,
        ..draw(
            0,
            Some(textured(&mut TextureSlots::default())),
            AlphaMode::Mask,
        )
    }];
    let mut frame = hdr(&[]);
    frame.visibility = Some(
        VisibilityFrame::with_mesh(view(frame)?, &mesh, &residents).with_lod_extent(Extent {
            width: 320,
            height: 200,
        }),
    );
    frame.draws = &draws;
    let triangles = collect(frame, 2)?;
    assert_eq!(triangles.len(), 2);
    assert_eq!(triangles[1].vertices[0].position, [12.0, 2.0, 3.0]);
    assert_eq!(triangles[1].alpha, AlphaMode::Mask);
    Ok(())
}

#[test]
fn collects_flat_and_material_triangle_streams_and_skips_composition() -> Result<()> {
    let flat = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]].map(|position| LightingVertex {
        position,
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.25, 0.5, 0.125, 0.75],
        emission: 4.0,
        ..Default::default()
    });
    let mut textures = TextureSlots::default();
    let material = Some(textured(&mut textures));
    let world = |x, side, alpha: AlphaMode| {
        [[x, 0.0, 0.0, 1.0], [x, 1.0, 0.0, 1.0], [x, 0.0, 1.0, 1.0]].map(|clip_position| Vertex {
            clip_position,
            normal_roughness: [1.0, 0.0, 0.0, 1.25],
            color: [0.5, 0.75, 1.0, 0.5],
            uv: [2.0, -1.0],
            view_metallic: [side, alpha.lighting_code(), 0.0, 0.0],
        })
    };
    let projected = Vertex {
        clip_position: [0.0, 0.0, 0.0, 1.0],
        color: [1.0; 4],
        ..Default::default()
    };
    let mut details = [MaterialDetailVertex::default(); 6];
    details[3].emissive_occlusion = [0.5, 0.25, 0.125, 1.0];
    let vertices = [
        world(20.0, 0.0, AlphaMode::Blend),
        world(10.0, 1.0, AlphaMode::Mask),
        [projected; 3],
        [projected; 3],
        [projected; 3],
        [projected; 3],
    ]
    .concat();
    let draws = [
        draw(3, material, AlphaMode::Mask),
        draw(
            6,
            Some(DrawTexture::WorldSprite(textures.insert(()))),
            AlphaMode::Opaque,
        ),
        draw(9, Some(DrawTexture::WorldGuide), AlphaMode::Opaque),
        draw(0, material, AlphaMode::Blend),
        draw(12, None, AlphaMode::Blend),
        draw(
            15,
            Some(DrawTexture::ScreenOverlay(None)),
            AlphaMode::Opaque,
        ),
    ];
    let frame = Frame {
        vertices: &vertices,
        material_details: &details,
        material_uvs: &[MaterialUvVertex::default(); 6],
        draws: &draws,
        ..hdr(&flat)
    };
    let triangles = collect(frame, 3)?;
    assert_eq!(triangles.len(), 3);
    assert_eq!(triangles[0].vertices[0].color, [0.25, 0.5, 0.125, 1.0]);
    assert_eq!(triangles[0].vertices[0].emissive, [1.0, 2.0, 0.5]);
    assert_eq!(triangles[0].material, None);
    assert!(triangles[0].double_sided);
    assert_eq!(triangles[1].material, material);
    assert_eq!(triangles[1].alpha, AlphaMode::Mask);
    assert!(!triangles[1].double_sided);
    assert_eq!(triangles[1].vertices[1].emissive, [0.5, 0.25, 0.125]);
    assert_eq!(triangles[1].vertices[2].position, [10.0, 0.0, 1.0]);
    assert_eq!(triangles[1].vertices[2].uv, [2.0, -1.0]);
    assert_eq!(triangles[2].alpha, AlphaMode::Blend);
    assert_eq!(triangles[2].vertices[0].position, [20.0, 0.0, 0.0]);
    Ok(())
}

#[test]
fn rejects_unsupported_and_malformed_frames() -> Result<()> {
    let frame = hdr(&[]);
    assert!(collect(frame, 0)?.is_empty());
    let ldr = Frame {
        lighting: None,
        ..frame
    };
    assert!(
        collect(ldr, 10)
            .unwrap_err()
            .to_string()
            .contains("requires an HDR frame")
    );
    let cubes = Frame {
        visibility: Some(VisibilityFrame::new(view(frame)?, &[])),
        ..frame
    };
    assert!(
        collect(cubes, 10)
            .unwrap_err()
            .to_string()
            .contains("requires an indexed material mesh")
    );
    let bad_range = Frame {
        draws: &[draw(
            u32::MAX,
            Some(textured(&mut TextureSlots::default())),
            AlphaMode::Mask,
        )],
        ..frame
    };
    let error = collect(bad_range, 10).unwrap_err();
    assert!(format!("{error:#}").contains("HDR material draw range overflow"));
    Ok(())
}
