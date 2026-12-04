use zeph_rhi::{
    ResidentVisibilityInstances, VisibilityFrame, VisibilityInstance, VisibilityLod,
    VisibilityMaterialVertex, VisibilityMesh, VisibilityView,
};

use super::*;

#[test]
#[ignore = "requires native Vulkan with 4x MSAA"]
fn native_indexed_standard_shares_stream_depth_and_composites_hud() -> Result<()> {
    let extent = Extent {
        width: 96,
        height: 64,
    };
    let view = VisibilityView::new(std::array::from_fn(|i| {
        std::array::from_fn(|j| f32::from(i == j))
    }))?;
    let mesh = VisibilityMesh::new_textured(
        [[-0.6, -0.8], [0.6, -0.8], [0.6, 0.8], [-0.6, 0.8]]
            .map(|[x, y]| VisibilityMaterialVertex {
                position: [x, y, 0.0],
                color: [1.0; 4],
                normal_roughness: [0.0, 0.0, 1.0, 1.5],
                tangent: [1.0, 0.0, 0.0, 1.0],
                surface: [0.0, 0.0, 0.5, 1.0],
                ..Default::default()
            })
            .to_vec(),
        vec![0, 1, 2, 0, 2, 3],
    )?;
    let residents = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.8, 1.0],
        color: [1.0; 4],
    }])?;
    let empty = ResidentVisibilityInstances::new(Vec::new())?;
    let quad = |[left, right]: [f32; 2], [bottom, top]: [f32; 2], depth, color| {
        [
            [left, bottom],
            [right, bottom],
            [right, top],
            [left, bottom],
            [right, top],
            [left, top],
        ]
        .map(|[x, y]| Vertex {
            clip_position: [x, y, depth, 1.0],
            color,
            ..Default::default()
        })
    };
    let vertices = [
        quad([-0.8, -0.35], [-0.55, 0.55], 0.9, [0.0, 1.0, 0.0, 1.0]),
        quad([0.35, 0.8], [-0.55, 0.55], 0.7, [0.0, 0.0, 1.0, 1.0]),
        quad([-0.22, 0.22], [0.2, 0.7], 0.35, [1.0; 4]),
        quad([-0.22, 0.0], [0.2, 0.7], 0.3, [0.0, 0.0, 1.0, 1.0]),
    ]
    .concat();
    let pixel = |pixels: &[u8], x, y| pixels.as_chunks::<4>().0[y * extent.width as usize + x];
    for anti_aliasing in AntiAliasing::SPATIAL {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                gpu_timing: true,
                validation: cfg!(target_os = "windows")
                    || std::env::var_os("VK_LAYER_PATH").is_some(),
            },
        )?;
        println!(
            "Native Vulkan {} ({anti_aliasing:?})",
            target.adapter_name()
        );
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let mut upload = |texel: [u8; 4]| {
            target.upload_texture(TextureUpload {
                extent: Extent {
                    width: 1,
                    height: 1,
                },
                format: TextureFormat::Rgba8Unorm,
                mips: &[texel.to_vec()],
            })
        };
        let red = upload([255, 0, 0, 255])?;
        let white = upload([255; 4])?;
        let green = upload([0, 255, 0, 128])?;
        let draw = |first_vertex, texture, alpha| Draw {
            first_vertex,
            vertex_count: 6,
            texture,
            alpha,
        };
        let indexed = [draw(
            0,
            Some(DrawTexture::DetailedMaterial {
                base_color: red,
                metallic_roughness: white,
                normal: white,
                occlusion: white,
                emissive: white,
                samplers: Default::default(),
                separate_uvs: true,
            }),
            AlphaMode::Opaque,
        )];
        let stream = [
            draw(0, None, AlphaMode::Opaque),
            draw(6, None, AlphaMode::Opaque),
            draw(
                18,
                Some(DrawTexture::ScreenOverlay(None)),
                AlphaMode::Opaque,
            ),
            draw(
                12,
                Some(DrawTexture::FilteredScreenOverlay(green)),
                AlphaMode::Blend,
            ),
        ];
        let batch = VisibilityFrame::with_mesh(view, &mesh, &residents);
        let pure = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &indexed,
            lighting: None,
            visibility: Some(batch),
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
        };
        let mixed = Frame {
            vertices: &vertices,
            visibility: Some(batch.with_stream_draws(&stream)),
            ..pure
        };
        let reference = target.draw_rgba8(pure)?;
        let pixels = target.draw_rgba8(mixed)?;
        assert_eq!(pixel(&pixels, 24, 32), [0, 255, 0, 255]);
        assert!(pixel(&reference, 72, 32)[0] > 120);
        assert_eq!(pixel(&pixels, 72, 32), pixel(&reference, 72, 32));
        assert_eq!(pixel(&pixels, 81, 32), [0, 0, 255, 255]);
        let layered_hud = pixel(&pixels, 44, 16);
        assert!(layered_hud[0] == 0 && layered_hud[1] > 170 && layered_hud[2] > 170);
        let world_hud = pixel(&pixels, 54, 16);
        assert!(world_hud[0] > 80 && world_hud[1] > 170 && world_hud[2] < 50);
        assert!(target.timed_frame(mixed)?.is_finite());
        let culled = target.draw_rgba8(Frame {
            visibility: Some(
                VisibilityFrame::with_mesh(view, &mesh, &empty).with_stream_draws(&stream),
            ),
            ..mixed
        })?;
        assert_eq!(pixel(&culled, 72, 32), [0, 0, 255, 255]);
        assert_eq!(pixel(&culled, 44, 16), layered_hud);
        assert_eq!(target.draw_rgba8(pure)?, reference);
    }
    Ok(())
}

#[test]
#[ignore = "requires native Vulkan with 4x MSAA"]
fn native_grouped_indexed_meshes_match_independent_camera_and_shadow_draws() -> Result<()> {
    let part = |color, indices| {
        VisibilityMesh::new_textured(
            [[-0.8, -0.8], [0.8, -0.8], [0.8, 0.8], [-0.8, 0.8]]
                .map(|[x, y]| VisibilityMaterialVertex {
                    position: [x, y, 0.0],
                    color,
                    normal_roughness: [0.0, 0.0, 1.0, 1.5],
                    surface: [0.0, 0.0, 0.5, 0.0],
                    ..Default::default()
                })
                .to_vec(),
            indices,
        )
    };
    let left = part([1.0, 0.0, 0.0, 1.0], vec![0, 1, 2, 0, 2, 3])?;
    let right = part([0.0, 1.0, 0.0, 1.0], vec![0, 1, 2])?;
    let mixed =
        VisibilityMesh::new_grouped(vec![(left.clone(), vec![6]), (right.clone(), vec![3])])?;
    let coarse_left = part([1.0, 0.0, 0.0, 1.0], vec![0, 1, 2])?;
    let adaptive = VisibilityMesh::new_grouped(vec![
        (
            left.clone().with_lods(
                vec![6],
                vec![VisibilityLod {
                    mesh: coarse_left.clone(),
                    error: 0.04,
                    draw_counts: vec![3],
                }],
            )?,
            vec![6],
        ),
        (right.clone(), vec![3]),
    ])?;
    let [a, b] = [-0.52, 0.52].map(|x| VisibilityInstance {
        center_half_size: [x, 0.0, 0.6, 0.32],
        color: [1.0; 4],
    });
    let left_instances = ResidentVisibilityInstances::new(vec![a])?;
    let right_instances = ResidentVisibilityInstances::new(vec![b])?;
    let both = ResidentVisibilityInstances::new_grouped(vec![vec![a], vec![b]], false)?;
    let only_right = ResidentVisibilityInstances::new_grouped(vec![vec![], vec![b]], false)?;
    let empty = ResidentVisibilityInstances::new_grouped(vec![vec![], vec![]], false)?;
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let view = VisibilityView::new(identity)?;
    let extent = Extent {
        width: 96,
        height: 56,
    };

    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                validation: cfg!(target_os = "windows"),
                ..Options::default()
            },
        )?;
        let texture = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [255; 4])?;
        let left_draw = Draw {
            first_vertex: 0,
            vertex_count: 6,
            alpha: AlphaMode::Opaque,
            texture: Some(DrawTexture::DetailedMaterial {
                base_color: texture,
                metallic_roughness: texture,
                normal: texture,
                occlusion: texture,
                emissive: texture,
                samplers: [TextureSampler::default(); 5],
                separate_uvs: true,
            }),
        };
        let right_draw = Draw {
            vertex_count: 3,
            alpha: AlphaMode::Mask,
            ..left_draw
        };
        let draws = [
            left_draw,
            Draw {
                first_vertex: 6,
                ..right_draw
            },
        ];
        let mut capture = |mesh: &VisibilityMesh,
                           residents: &ResidentVisibilityInstances,
                           draws: &[Draw],
                           lighting| {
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
                    VisibilityFrame::with_mesh(view, mesh, residents).with_lod_extent(extent),
                ),
            })
        };
        let a = capture(&left, &left_instances, &[left_draw], None)?;
        let b = capture(&right, &right_instances, &[right_draw], None)?;
        let cleared = capture(&mixed, &empty, &draws, None)?;
        assert_ne!(a, cleared);
        assert_ne!(b, cleared);
        assert_eq!(capture(&mixed, &only_right, &draws, None)?, b);
        let combined = combine_disjoint(a, &b);
        assert_eq!(capture(&mixed, &both, &draws, None)?, combined);
        let coarse_draw = Draw {
            vertex_count: 3,
            ..left_draw
        };
        let coarse = capture(&coarse_left, &left_instances, &[coarse_draw], None)?;
        let combined_detail = combine_disjoint(coarse, &b);
        assert_ne!(combined_detail, combined);
        assert_eq!(capture(&adaptive, &both, &draws, None)?, combined_detail);
        assert_eq!(capture(&adaptive, &empty, &draws, None)?, cleared);
        assert_eq!(capture(&adaptive, &both, &draws, None)?, combined_detail);

        let shadow_atlas = |light_matrix| LightingFrame {
            radiance_3d: None,
            environment: None,
            material_decals: None,
            vertices: &[],
            uniforms: LightingUniforms {
                camera_matrix: identity,
                light_matrix,
                eye: [0.0, 0.0, 1.0, 0.0],
                sun: [0.0, 0.0, 1.0, 3.0],
                settings: [0.0, 0.0, 1.0, 0.0],
                view_depth: [0.0, 0.0, -1.0, 8.0],
                ..bytemuck::Zeroable::zeroed()
            },
        };
        let full = capture(&mixed, &both, &draws, Some(shadow_atlas(identity)))?;
        assert_eq!(
            capture(&adaptive, &both, &draws, Some(shadow_atlas(identity)))?,
            full
        );
        assert_ne!(
            full,
            capture(&mixed, &only_right, &draws, Some(shadow_atlas(identity)))?
        );
        let mut partial = identity;
        partial[0][0] = 3.0;
        partial[3][0] = -1.5;
        let cropped = Some(shadow_atlas(partial));
        let reference = capture(&right, &right_instances, &[right_draw], cropped)?;
        assert_ne!(reference, capture(&mixed, &empty, &draws, cropped)?);
        assert_eq!(capture(&mixed, &both, &draws, cropped)?, reference);
        println!(
            "Native Vulkan {anti_aliasing:?}: mixed LOD camera, full-detail shadows, and clipped shadow pixels match independent references"
        );
    }
    Ok(())
}

fn combine_disjoint(mut first: Vec<u8>, second: &[u8]) -> Vec<u8> {
    for (output, pixel) in first
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(second.as_chunks::<4>().0)
    {
        if *pixel != [0, 0, 0, 255] {
            assert_eq!(*output, [0, 0, 0, 255]);
            *output = *pixel;
        }
    }
    first
}
