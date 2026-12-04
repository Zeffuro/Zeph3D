use zeph_rhi::{
    AoUniform, IndexedTransparency, LocalLightUniform, ResidentVisibilityInstances,
    ShadowCascadeUniform, TextureFormat, VisibilityBasis, VisibilityBasisUpdate, VisibilityFrame,
    VisibilityInstance, VisibilityMaterialVertex, VisibilityMesh, VisibilityView,
};

use super::*;

#[test]
#[ignore = "requires native Vulkan with weighted blending and the validation layer on Windows"]
fn native_vulkan_indexed_shared_basis_matches_independently_baked_geometry() -> Result<()> {
    let extent = Extent {
        width: 96,
        height: 64,
    };
    let mut target = VulkanOffscreen::new_with_options(
        extent,
        Options {
            validation: cfg!(target_os = "windows"),
            ..Options::default()
        },
    )?;
    println!("Indexed basis on {}", target.adapter_name());
    let mut oit = crate::oit::OitCache::default();
    assert_eq!(
        oit.mode(
            &target.gpu,
            target.resources.pipelines.oit_config(target.extent, false)
        )?,
        IndexedTransparency::Weighted
    );
    let view = VisibilityView::new(std::array::from_fn(|i| {
        std::array::from_fn(|j| f32::from(i == j))
    }))?;
    let white = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [255; 4])?;
    let draw = |first_vertex, alpha| Draw {
        first_vertex,
        vertex_count: 3,
        texture: Some(DrawTexture::DetailedMaterial {
            base_color: white,
            metallic_roughness: white,
            normal: white,
            occlusion: white,
            emissive: white,
            samplers: Default::default(),
            separate_uvs: true,
        }),
        alpha,
    };
    let vertices =
        [[-0.75, -0.5], [0.75, -0.5], [-0.75, 0.5]].map(|[x, y]| VisibilityMaterialVertex {
            position: [x, y, 0.0],
            color: [0.85, 0.4, 0.1, 0.75],
            normal_roughness: [1.0, 0.0, 0.0, 1.5],
            tangent: [0.0, 1.0, 0.0, 1.0],
            emissive_occlusion: [0.25, 0.12, 0.02, 1.0],
            surface: [0.0, 0.0, 0.5, 1.0],
            ..Default::default()
        });
    let shared = VisibilityMesh::new_authored(vertices.to_vec(), vec![0, 1, 2], vec![vec![3]])?;
    let pose = |x, half| VisibilityInstance {
        center_half_size: [x, 0.0, 0.5, half],
        color: [1.0; 4],
    };
    let rest = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![pose(-0.5, 0.25), pose(0.5, 0.25)]],
        [0],
    )?;
    let control = ResidentVisibilityInstances::new_authored_groups(vec![
        vec![pose(-0.5, 0.5)],
        vec![pose(0.5, 0.25)],
    ])?;
    let moved_bounds = pose(-0.5, 0.5).center_half_size;
    let change = |previous: &ResidentVisibilityInstances, sign: f32| {
        previous.with_rest_basis_updates(&[VisibilityBasisUpdate {
            slot: 0,
            bounds: moved_bounds,
            basis: Some(VisibilityBasis::from_columns([
                [0.0, sign * 0.5, 0.0],
                [-sign * 0.25, 0.0, 0.0],
                [0.0, 0.0, 0.25],
            ])?),
        }])
    };
    let lean = change(&rest, 1.0)?;
    let step = change(&lean, -1.0)?;
    assert_eq!(
        lean.as_slice()[0].center_half_size,
        step.as_slice()[0].center_half_size
    );
    let restored = step.with_rest_basis_updates(&[VisibilityBasisUpdate {
        slot: 0,
        bounds: pose(-0.5, 0.25).center_half_size,
        basis: None,
    }])?;
    let bake = |sign: f32| {
        let baked = vertices.map(|vertex| {
            let [x, y, z] = vertex.position;
            VisibilityMaterialVertex {
                position: [-sign * 0.5 * y, sign * x, 0.5 * z],
                normal_roughness: [0.0, sign, 0.0, vertex.normal_roughness[3]],
                tangent: [-sign, 0.0, 0.0, vertex.tangent[3]],
                ..vertex
            }
        });
        VisibilityMesh::new_authored(
            [baked, vertices].concat(),
            vec![0, 1, 2, 3, 4, 5],
            vec![vec![3], vec![3]],
        )
    };
    let controls = [bake(1.0)?, bake(-1.0)?];
    let stride = extent.width as usize * 4;
    let uniforms = test_lighting(*view.clip_from_world());
    for (alpha, mode, hdr) in [
        (AlphaMode::Opaque, IndexedTransparency::Sorted, None),
        (AlphaMode::Blend, IndexedTransparency::Sorted, None),
        (AlphaMode::Blend, IndexedTransparency::Weighted, None),
        (AlphaMode::Opaque, IndexedTransparency::Sorted, Some(0.0)),
        (AlphaMode::Opaque, IndexedTransparency::Sorted, Some(1.0)),
        (AlphaMode::Opaque, IndexedTransparency::Sorted, Some(12.0)),
        (AlphaMode::Blend, IndexedTransparency::Sorted, Some(0.0)),
        (AlphaMode::Blend, IndexedTransparency::Weighted, Some(0.0)),
    ] {
        let lighting = hdr.map(|debug| {
            let mut uniforms = uniforms;
            uniforms.settings[2] = debug;
            LightingFrame {
                uniforms,
                vertices: &[],
                environment: None,
                material_decals: None,
                radiance_3d: None,
            }
        });
        let draws = [draw(0, alpha)];
        let control_draws = [draw(0, alpha), draw(3, alpha)];
        let mut render =
            |mesh: &VisibilityMesh, residents: &ResidentVisibilityInstances, draws: &[Draw]| {
                target.draw_rgba8(Frame {
                    clear: [0.0, 0.0, 0.0, 1.0],
                    vertices: &[],
                    material_details: &[],
                    material_uvs: &[],
                    draws,
                    lighting,
                    project_surfaces: &[],
                    terrain: None,
                    radiance_2d: None,
                    visibility: Some(
                        VisibilityFrame::with_mesh(view, mesh, residents).with_transparency(mode),
                    ),
                })
            };
        let start = render(&shared, &rest, &draws)?;
        if lighting.is_none() {
            assert!(start.chunks_exact(stride).any(|row| {
                row[stride / 2..]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|rgba| *rgba != [0, 0, 0, 255])
            }));
        }
        let first = render(&shared, &lean, &draws)?;
        assert_ne!(first, start, "{alpha:?} {mode:?} HDR {hdr:?}");
        assert_eq!(first, render(&shared, &lean, &draws)?);
        let second = render(&shared, &step, &draws)?;
        assert_ne!(second, first, "{alpha:?} {mode:?} HDR {hdr:?}");
        assert_eq!(second, render(&shared, &step, &draws)?);
        assert_eq!(start, render(&shared, &restored, &draws)?);
        for (moved, baked) in [first, second].into_iter().zip(&controls) {
            assert_eq!(
                moved,
                render(baked, &control, &control_draws)?,
                "{alpha:?} {mode:?} HDR {hdr:?}"
            );
            if lighting.is_none() {
                assert!(
                    moved
                        .chunks_exact(stride)
                        .zip(start.chunks_exact(stride))
                        .all(|(moved, start)| moved[stride / 2..] == start[stride / 2..])
                );
            }
        }
    }
    target.unload_texture(white)?;
    Ok(())
}

fn test_lighting(identity: [[f32; 4]; 4]) -> LightingUniforms {
    let spot = LocalLightUniform {
        position_range: [8.0, 0.0, 1.25, 3.0],
        color_intensity: [1.0; 4],
        direction_inner_cos: [0.0, 0.0, -1.0, 0.95],
        cone: [0.75, 1.0, 1.0, 0.0],
    };
    let mut lighting = LightingUniforms {
        camera_matrix: identity,
        light_matrix: identity,
        eye: [0.0, 0.0, 1.0, 1.0],
        sun: [0.0, 0.0, 1.0, 0.0],
        local_light_count: [3, 0, 0, 0],
        ao: AoUniform {
            settings: [1.0, 1.0, 0.0, 0.0],
        },
        view_depth: [0.0, 0.0, -1.0, 8.0],
        shadow_cascades: ShadowCascadeUniform {
            far_matrix: identity,
            depth: [3.0, 4.0, 9.0, 10.0],
            bias: [0.001, 0.001, 0.0, 0.0],
        },
        ..bytemuck::Zeroable::zeroed()
    };
    lighting.local_lights[0] = spot;
    lighting.local_lights[1] = LocalLightUniform {
        cone: [0.75, 1.0, 2.0, 0.0],
        ..spot
    };
    lighting.local_lights[2] = LocalLightUniform {
        position_range: [0.0, 0.0, 1.25, 3.0],
        color_intensity: [1.0; 4],
        cone: [0.0, 0.0, 3.0, 0.0],
        ..Default::default()
    };
    lighting.local_shadows.counts[0] = 8;
    let mut outside = identity;
    outside[3][0] = 8.0;
    lighting.local_shadows.matrices.fill(outside);
    lighting.local_shadows.matrices[7] = identity;
    lighting
}
