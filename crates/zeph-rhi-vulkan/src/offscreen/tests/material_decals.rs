use bytemuck::Zeroable;
use zeph_rhi::{
    MaterialDecalFrame, MaterialDecalProjector, MaterialDecalTiles, MaterialDecalUniform,
    ResidentVisibilityInstances, VisibilityFrame, VisibilityInstance, VisibilityMaterialVertex,
    VisibilityMesh, VisibilityView,
};

use super::*;

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_hdr_material_decals_bind_and_retire_atlases_across_receiver_lanes() -> Result<()> {
    let extent = Extent {
        width: 96,
        height: 48,
    };
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let corners = [[-0.8, -0.8], [0.8, -0.8], [0.8, 0.8], [-0.8, 0.8]];
    let indices = [0, 1, 2, 0, 2, 3];
    let mesh = VisibilityMesh::new_textured(
        corners
            .map(|[x, y]| VisibilityMaterialVertex {
                position: [x, y, 0.0],
                color: [1.0; 4],
                normal_roughness: [0.0, 0.0, 1.0, 1.5],
                ..Default::default()
            })
            .to_vec(),
        indices.to_vec(),
    )?;
    let instances = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.5, 1.0],
        color: [1.0; 4],
    }])?;
    let view = VisibilityView::with_eye(identity, [0.0, 0.0, 1.0, 1.0])?;
    let vertices = indices.map(|index| {
        let [x, y] = corners[index as usize];
        LightingVertex {
            position: [x, y, 0.5],
            normal: [0.0, 0.0, 1.0],
            albedo_metallic: [1.0, 1.0, 1.0, 0.0],
            roughness: 0.5,
            emission: 0.0,
        }
    });
    let mut projectors = MaterialDecalUniform::zeroed();
    projectors.count_and_grid = [1, 5, 3, 2];
    projectors.rects[0] = [0, 0, 1, 1];
    projectors.projectors[0] = MaterialDecalProjector {
        local_from_world: [
            [4.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
        direction: [0.0, 0.0, 1.0, 0.0],
        weights: [1.0, 0.0, 1.0, 0.0],
        color: [0, 1, 1, 1],
        normal: [0, 1, 1, 1],
        ..MaterialDecalProjector::zeroed()
    };
    let mut tiles = MaterialDecalTiles::zeroed();
    tiles.masks[0] = [1 << 16, 0, 1, 0];
    let empty_tiles = MaterialDecalTiles::zeroed();
    let sample = |bytes: &[u8], x| bytes.as_chunks::<4>().0[(12 * extent.width + x) as usize];

    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                validation: cfg!(target_os = "windows")
                    || std::env::var_os("VK_LAYER_PATH").is_some(),
                ..Options::default()
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        for indexed in [false, true] {
            let mask = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [255; 4])?;
            let clear = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [255, 255, 255, 0])?;
            let positive =
                upload_texel(&mut target, TextureFormat::Rgba8Unorm, [255, 128, 255, 255])?;
            let negative =
                upload_texel(&mut target, TextureFormat::Rgba8Unorm, [0, 128, 255, 255])?;
            let white = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [255; 4])?;
            let draws = [Draw {
                first_vertex: 0,
                vertex_count: 6,
                texture: Some(DrawTexture::SolidMaterial { white }),
                alpha: AlphaMode::Opaque,
            }];
            let frame = |material_decals| Frame {
                clear: [0.0, 0.0, 0.0, 1.0],
                vertices: &[],
                material_details: &[],
                material_uvs: &[],
                draws: if indexed { &draws } else { &[] },
                lighting: Some(LightingFrame {
                    vertices: if indexed { &[] } else { &vertices },
                    uniforms: LightingUniforms {
                        camera_matrix: identity,
                        light_matrix: identity,
                        eye: [0.0, 0.0, 1.0, 1.0],
                        sun: [0.0, 0.0, 1.0, 0.0],
                        settings: [0.0, 0.0, 2.0, 0.0],
                        ..LightingUniforms::zeroed()
                    },
                    environment: None,
                    material_decals,
                    radiance_3d: None,
                }),
                visibility: indexed.then(|| VisibilityFrame::with_mesh(view, &mesh, &instances)),
                project_surfaces: &[],
                terrain: None,
                radiance_2d: None,
            };
            let decal_with_grid = |color_atlas, data_atlas, tiles, grid_extent| {
                frame(Some(MaterialDecalFrame {
                    color_atlas,
                    data_atlas,
                    projectors: &projectors,
                    tiles,
                    grid_extent,
                }))
            };
            let decal =
                |color_atlas, data_atlas| decal_with_grid(color_atlas, data_atlas, &tiles, extent);
            let base = target.draw_rgba8(frame(None))?;
            let first = target.draw_rgba8(decal(mask, positive))?;
            let second = target.draw_rgba8(decal(mask, negative))?;
            assert_eq!(
                base,
                target.draw_rgba8(decal_with_grid(mask, positive, &empty_tiles, extent))?
            );
            assert_eq!(
                first,
                target.draw_rgba8(decal_with_grid(
                    mask,
                    positive,
                    &empty_tiles,
                    Extent {
                        width: 95,
                        ..extent
                    },
                ))?
            );
            let bare = sample(&base, 47);
            let plus = sample(&first, 47);
            let minus = sample(&second, 47);
            assert_ne!(bare, [0, 0, 0, 255]);
            assert!(
                plus[0] > bare[0] && bare[0] > minus[0],
                "{plus:?} {bare:?} {minus:?}"
            );
            for other in [&first, &second] {
                assert_eq!(sample(other, 24), sample(&base, 24));
            }
            assert_eq!(base, target.draw_rgba8(decal(clear, positive))?);
            assert_eq!(base, target.draw_rgba8(frame(None))?);
            assert_eq!(second, target.draw_rgba8(decal(mask, negative))?);
            target.unload_texture(negative)?;
            assert!(
                target
                    .draw_rgba8(decal(mask, negative))
                    .unwrap_err()
                    .to_string()
                    .contains("invalid Vulkan texture handle")
            );
            assert_eq!(base, target.draw_rgba8(frame(None))?);
            assert_eq!(first, target.draw_rgba8(decal(mask, positive))?);
            for handle in [mask, clear, positive, white] {
                target.unload_texture(handle)?;
            }
            println!("{anti_aliasing:?}, indexed: {indexed}, pixel: {plus:?} {bare:?} {minus:?}");
        }
    }
    Ok(())
}
