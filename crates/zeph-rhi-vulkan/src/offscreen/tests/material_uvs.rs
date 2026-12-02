use zeph_rhi::MaterialUvVertex;

use super::*;

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_material_uvs_sample_each_role_across_alpha_and_aa_modes() -> Result<()> {
    let extent = Extent {
        width: 16,
        height: 16,
    };
    let left = [0.25, 0.5];
    let right = [0.75, 0.5];
    let vertices = [
        quad([-1.0, 1.0], 0.4, [0.07, 0.1, 0.2, 1.0]),
        quad([-1.0, 1.0], 0.8, [0.75, 0.6, 0.4, 1.0]).map(|mut vertex| {
            vertex.uv = left;
            vertex.normal_roughness = [0.0, 0.0, 1.0, 1.5];
            vertex.view_metallic = [0.0, 0.0, 1.0, 1.0];
            vertex
        }),
    ]
    .concat();
    let details = [MaterialDetailVertex {
        tangent: [1.0, 0.0, 0.0, 1.0],
        emissive_occlusion: [0.2, 0.3, 0.4, 1.0],
        normal_scale: 1.0,
        alpha_cutoff: 0.5,
    }; 12];
    let sampler = TextureSampler::default();

    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                validation: cfg!(target_os = "windows"),
                ..Options::default()
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let base_color = upload_pair(&mut target, [255, 255, 255, 191], [0; 4])?;
        let mut maps = [base_color; 4];
        let mut alternate = [base_color; 4];
        let texels = [
            ([0, 255, 0, 255], [0, 64, 255, 255]),
            ([128, 128, 255, 255], [255, 128, 128, 255]),
            ([255; 4], [0, 0, 0, 255]),
            ([0, 0, 0, 255], [32, 96, 224, 255]),
        ];
        for (role, (first, second)) in texels.into_iter().enumerate() {
            maps[role] = upload_pair(&mut target, first, second)?;
            alternate[role] = upload_texel(&mut target, TextureFormat::Rgba8Unorm, second)?;
        }
        for detailed in [false, true] {
            for alpha in [AlphaMode::Opaque, AlphaMode::Mask, AlphaMode::Blend] {
                let draws = |maps: [TextureHandle; 4], separate_uvs| {
                    let [metallic_roughness, normal, occlusion, emissive] = maps;
                    [
                        Draw {
                            first_vertex: 0,
                            vertex_count: 6,
                            alpha: AlphaMode::Opaque,
                            texture: None,
                        },
                        Draw {
                            first_vertex: 6,
                            vertex_count: 6,
                            alpha,
                            texture: Some(if detailed {
                                DrawTexture::DetailedMaterial {
                                    base_color,
                                    metallic_roughness,
                                    normal,
                                    occlusion,
                                    emissive,
                                    samplers: [sampler; 5],
                                    separate_uvs,
                                }
                            } else {
                                DrawTexture::Material {
                                    base_color,
                                    metallic_roughness,
                                    samplers: [sampler; 2],
                                    separate_uvs,
                                }
                            }),
                        },
                    ]
                };
                let legacy_draws = draws(maps, false);
                let frame = Frame {
                    clear: [0.0, 0.0, 0.0, 1.0],
                    vertices: &vertices,
                    material_details: if detailed || alpha == AlphaMode::Mask {
                        &details
                    } else {
                        &[]
                    },
                    material_uvs: &[],
                    draws: &legacy_draws,
                    lighting: None,
                    project_surfaces: &[],
                    terrain: None,
                    radiance_2d: None,
                    visibility: None,
                };
                let baseline = target.draw_rgba8(frame)?;
                let mixed_draws = draws(maps, true);
                let mixed = Frame {
                    draws: &mixed_draws,
                    ..frame
                };
                assert!(
                    target
                        .draw_rgba8(mixed)
                        .unwrap_err()
                        .to_string()
                        .contains("material UV vertices")
                );
                let roles = if detailed { 4 } else { 1 };
                for role in 0..roles {
                    let mut coordinates = [left; 4];
                    coordinates[role] = right;
                    let [metallic_roughness, normal, occlusion, emissive] = coordinates;
                    let mut uvs = [MaterialUvVertex::default(); 12];
                    uvs[6..].fill(MaterialUvVertex {
                        metallic_roughness,
                        normal,
                        occlusion,
                        emissive,
                    });
                    let mut reference_maps = maps;
                    reference_maps[role] = alternate[role];
                    let expected = target.draw_rgba8(Frame {
                        draws: &draws(reference_maps, false),
                        ..frame
                    })?;
                    let actual = target.draw_rgba8(Frame {
                        material_uvs: &uvs,
                        ..mixed
                    })?;
                    let case = (anti_aliasing, detailed, alpha, role);
                    assert!(
                        baseline != expected,
                        "map variation was invisible for {case:?}"
                    );
                    assert!(actual == expected, "mixed UV pixels differ for {case:?}");
                }
                assert!(target.draw_rgba8(frame)? == baseline);
            }
        }
        println!(
            "{}: mixed UV pixels matched all material and alpha variants",
            anti_aliasing.as_str()
        );
    }
    Ok(())
}

fn upload_pair(
    target: &mut VulkanOffscreen,
    left: [u8; 4],
    right: [u8; 4],
) -> Result<TextureHandle> {
    target.upload_texture(TextureUpload {
        extent: Extent {
            width: 2,
            height: 1,
        },
        format: TextureFormat::Rgba8Unorm,
        mips: &[[left, right].concat()],
    })
}
