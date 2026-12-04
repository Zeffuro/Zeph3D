use super::*;

const WORLD_TRIANGLES: usize = MAX_VERTICES / 3;
const UI_TRIANGLES: usize = MAX_UI_VERTICES / 3;

const BUDGET_CASES: [(usize, usize, Option<&str>); 3] = [
    (WORLD_TRIANGLES, UI_TRIANGLES, None),
    (
        WORLD_TRIANGLES + 1,
        UI_TRIANGLES - 1,
        Some("world exceeds the vertex submission limit"),
    ),
    (
        WORLD_TRIANGLES - 1,
        UI_TRIANGLES + 1,
        Some("runtime UI exceeds the vertex submission limit"),
    ),
];

fn frame<'a>(vertices: &'a [Vertex], draws: &'a [Draw]) -> Frame<'a> {
    Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices,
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

fn draws(world_triangles: usize, ui_triangles: usize, texture: TextureHandle) -> [Draw; 2] {
    let world_vertices = (world_triangles * 3) as u32;
    [
        Draw {
            first_vertex: 0,
            vertex_count: world_vertices,
            texture: None,
            alpha: AlphaMode::Opaque,
        },
        Draw {
            first_vertex: world_vertices,
            vertex_count: (ui_triangles * 3) as u32,
            texture: Some(DrawTexture::FilteredScreenOverlay(texture)),
            alpha: AlphaMode::Blend,
        },
    ]
}

fn check(result: Result<()>, error: Option<&str>) -> Result<()> {
    if let Some(message) = error {
        assert_eq!(result.unwrap_err().to_string(), message);
    } else {
        result?;
    }
    Ok(())
}

#[test]
fn standard_and_mixed_indexed_streams_have_independent_world_and_ui_budgets() -> Result<()> {
    let texture = TextureSlots::default().insert(());
    let vertices = vec![
        Vertex {
            color: [1.0; 4],
            ..Vertex::default()
        };
        3 * (WORLD_TRIANGLES + UI_TRIANGLES)
    ];
    let details = vec![MaterialDetailVertex::default(); vertices.len()];
    let uvs = vec![MaterialUvVertex::default(); vertices.len()];
    let mesh = VisibilityMesh::new(vec![[0.0; 4]; 3], vec![0, 1, 2])?;
    let instances = ResidentVisibilityInstances::new(Vec::new())?;
    let view = VisibilityView::new(std::array::from_fn(|i| {
        std::array::from_fn(|j| f32::from(i == j))
    }))?;
    let indexed = VisibilityFrame::with_mesh(view, &mesh, &instances);

    for (world, ui, error) in BUDGET_CASES {
        let mut draws = draws(world, ui, texture);
        draws[0].texture = Some(DrawTexture::DetailedMaterial {
            base_color: texture,
            metallic_roughness: texture,
            normal: texture,
            occlusion: texture,
            emissive: texture,
            samplers: Default::default(),
            separate_uvs: true,
        });
        let standard = Frame {
            material_details: &details,
            material_uvs: &uvs,
            ..frame(&vertices, &draws)
        };
        check(standard.validate(), error)?;
        check(
            Frame {
                draws: &[],
                visibility: Some(indexed.with_stream_draws(&draws)),
                ..standard
            }
            .validate(),
            error,
        )?;
    }
    Ok(())
}

#[test]
fn hdr_stream_budgets_follow_existing_overlay_classification_and_order() -> Result<()> {
    let texture = TextureSlots::default().insert(());
    let vertices = vec![
        Vertex {
            clip_position: [0.0, 0.0, 0.5, 1.0],
            color: [1.0; 4],
            ..Vertex::default()
        };
        3 * (WORLD_TRIANGLES + UI_TRIANGLES)
    ];
    for (world, ui, error) in BUDGET_CASES {
        let mut draws = draws(world, ui, texture);
        draws[0].texture = Some(DrawTexture::WorldCutoutSprite(texture));
        check(
            lighting_material::validate(&frame(&vertices, &draws), 0),
            error,
        )?;
        // Legacy solid HDR draws also represent screen overlays.
        draws[1].texture = None;
        draws[1].alpha = AlphaMode::Opaque;
        check(
            lighting_material::validate(&frame(&vertices, &draws), 0),
            error,
        )?;
        draws.swap(0, 1);
        assert!(lighting_material::validate(&frame(&vertices, &draws), 0).is_err());
    }
    Ok(())
}
