use zeph_rhi::{
    AlphaMode, Draw, DrawTexture, IndexedTransparency, LightingFrame, TextureFormat, TextureUpload,
    VisibilityBasis, VisibilityBasisUpdate, VisibilityMaterialVertex,
};

use super::*;

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_indexed_shared_basis_matches_independently_baked_geometry() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let extent = Extent {
        width: 96,
        height: 64,
    };
    let mut target = WgpuOffscreen::new_with_options(
        extent,
        Options {
            validation: true,
            ..Default::default()
        },
    )?;
    println!("Indexed basis adapter {}", target.adapter_name());
    let view = VisibilityView::new(std::array::from_fn(|i| {
        std::array::from_fn(|j| f32::from(i == j))
    }))?;
    let white = target.upload_texture(TextureUpload {
        extent: Extent {
            width: 1,
            height: 1,
        },
        format: TextureFormat::Rgba8Unorm,
        mips: &[vec![255; 4]],
    })?;
    let normal_map = target.upload_texture(TextureUpload {
        extent: Extent {
            width: 1,
            height: 1,
        },
        format: TextureFormat::Rgba8Unorm,
        mips: &[vec![230, 152, 214, 255]],
    })?;
    let draw = |first_vertex, alpha| Draw {
        first_vertex,
        vertex_count: 3,
        texture: Some(DrawTexture::DetailedMaterial {
            base_color: white,
            metallic_roughness: white,
            normal: normal_map,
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
            normal_roughness: [0.0, 1.0, 0.0, 1.5],
            tangent: [1.0, 0.0, 0.0, 1.0],
            emissive_occlusion: [0.25, 0.12, 0.02, 1.0],
            surface: [0.0, 1.0, 0.5, 1.0],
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
    let split = ResidentVisibilityInstances::new_partitioned_authored_groups(
        vec![vec![pose(-0.5, 0.25)], vec![pose(0.5, 0.25)]],
        [0],
    )?;
    let control_mesh = |baked: [VisibilityMaterialVertex; 3]| {
        VisibilityMesh::new_authored(
            [baked, vertices].concat(),
            vec![0, 1, 2, 3, 4, 5],
            vec![vec![3], vec![3]],
        )
    };
    let static_frame = indexed_frame(view, &shared, &rest);
    let split_mesh = control_mesh(vertices)?;
    let rest_without_script = target.draw_rgba8(Frame {
        draws: &[draw(0, AlphaMode::Opaque)],
        ..static_frame
    })?;
    assert_eq!(target.render.visibility.affine_preparation_counts(), (0, 0));
    let mut lighting = super::indexed_hdr::lighting();
    lighting.camera_matrix = *view.clip_from_world();
    lighting.local_shadows.matrices[7] = *view.clip_from_world();
    for (alpha, mode, hdr_view) in [
        (AlphaMode::Opaque, IndexedTransparency::Sorted, None),
        (AlphaMode::Blend, IndexedTransparency::Sorted, None),
        (AlphaMode::Blend, IndexedTransparency::Weighted, None),
        (AlphaMode::Opaque, IndexedTransparency::Sorted, Some(0.0)),
        (AlphaMode::Opaque, IndexedTransparency::Sorted, Some(1.0)),
        (AlphaMode::Opaque, IndexedTransparency::Sorted, Some(12.0)),
        (AlphaMode::Blend, IndexedTransparency::Sorted, Some(0.0)),
        (AlphaMode::Blend, IndexedTransparency::Weighted, Some(0.0)),
    ] {
        let lighting = hdr_view.map(|debug| {
            let mut uniforms = lighting;
            uniforms.settings[2] = debug;
            LightingFrame {
                uniforms,
                vertices: &[],
                environment: None,
                radiance_3d: None,
                material_decals: None,
            }
        });
        let draws = [draw(0, alpha)];
        let control_draws = [draw(0, alpha), draw(3, alpha)];
        let script_bases = lighting.is_none() && alpha == AlphaMode::Opaque;
        let mut render =
            |mesh: &VisibilityMesh, residents: &ResidentVisibilityInstances, draws: &[Draw]| {
                let frame = indexed_frame(view, mesh, residents);
                target.draw_rgba8(Frame {
                    draws,
                    lighting,
                    visibility: Some(
                        frame
                            .visibility
                            .unwrap()
                            .with_transparency(mode)
                            .with_script_bases(script_bases),
                    ),
                    ..frame
                })
            };
        let start = render(&shared, &rest, &draws)?;
        if script_bases {
            assert_eq!(start, rest_without_script);
        }
        let mut prior = rest.clone();
        let mut previous = start.clone();
        let mut controls = Vec::new();
        for (sign, shear) in [(1.0, false), (-1.0, false), (1.0, true), (-1.0, true)] {
            let (columns, normal, tangent) = if shear {
                (
                    [
                        [0.25, sign * 0.1875, 0.0],
                        [0.0, 0.25, 0.0],
                        [0.0, 0.0, 0.125],
                    ],
                    [-sign * 0.6, 0.8, 0.0],
                    [0.8, sign * 0.6, 0.0],
                )
            } else {
                (
                    [
                        [0.0, sign * 0.5, 0.0],
                        [-sign * 0.25, 0.0, 0.0],
                        [0.0, 0.0, 0.25],
                    ],
                    [-sign, 0.0, 0.0],
                    [0.0, sign, 0.0],
                )
            };
            let basis = VisibilityBasis::from_columns(columns)?;
            let changed = prior.with_rest_basis_updates(&[VisibilityBasisUpdate {
                slot: 0,
                bounds: pose(-0.5, 0.5).center_half_size,
                basis: Some(basis),
            }])?;
            let baked_vertices = vertices.map(|vertex| {
                let [x, y, z] = vertex.position;
                VisibilityMaterialVertex {
                    position: if shear {
                        [0.5 * x, sign * 0.375 * x + 0.5 * y, 0.25 * z]
                    } else {
                        [-sign * 0.5 * y, sign * x, 0.5 * z]
                    },
                    normal_roughness: [normal[0], normal[1], normal[2], vertex.normal_roughness[3]],
                    tangent: [tangent[0], tangent[1], tangent[2], vertex.tangent[3]],
                    ..vertex
                }
            });
            let image = render(&shared, &changed, &draws)?;
            assert_ne!(image, previous);
            assert_eq!(image, render(&shared, &changed, &draws)?);
            if lighting.is_some() && alpha == AlphaMode::Opaque {
                let two_groups = split.with_rest_basis_updates(&[VisibilityBasisUpdate {
                    slot: 0,
                    bounds: pose(-0.5, 0.5).center_half_size,
                    basis: Some(basis),
                }])?;
                assert_eq!(image, render(&split_mesh, &two_groups, &control_draws)?);
            }
            if script_bases && shear && sign > 0.0 {
                let wrong_tangent = control_mesh(baked_vertices.map(|mut vertex| {
                    for axis in &mut vertex.tangent[..3] {
                        *axis = -*axis;
                    }
                    vertex
                }))?;
                assert_ne!(image, render(&wrong_tangent, &control, &control_draws)?);
            }
            if lighting.is_none() {
                let row = extent.width as usize * 4;
                assert!(
                    image
                        .chunks_exact(row)
                        .zip(start.chunks_exact(row))
                        .all(|(moved, start)| moved[row / 2..] == start[row / 2..])
                );
            }
            prior = changed;
            previous.clone_from(&image);
            controls.push((control_mesh(baked_vertices)?, image));
        }
        let restored = prior.with_rest_basis_updates(&[VisibilityBasisUpdate {
            slot: 0,
            bounds: pose(-0.5, 0.25).center_half_size,
            basis: None,
        }])?;
        assert_eq!(start, render(&shared, &restored, &draws)?);
        for (baked, expected) in controls {
            assert_eq!(expected, render(&baked, &control, &control_draws)?);
        }
    }
    assert_eq!(target.render.visibility.affine_preparation_counts(), (0, 0));
    Ok(())
}
