use zeph_rhi::{
    AoUniform, MaterialUvVertex, ResidentVisibilityInstances, ShadowCascadeUniform,
    VisibilityFrame, VisibilityInstance, VisibilityMaterialVertex, VisibilityMesh, VisibilityView,
};

use super::*;

#[derive(Clone, Copy, Debug)]
enum Route {
    Streamed { detailed: bool, separate_uvs: bool },
    Indexed,
    Hdr { indexed: bool, ao: bool },
}

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_alpha_to_coverage_masks_color_and_depth_in_all_raster_paths() -> Result<()> {
    const SIZE: u32 = 80;
    let extent = Extent {
        width: SIZE,
        height: SIZE,
    };
    let eye = [0.0, 0.0, 1.0, 1.0];
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let view = VisibilityView::with_eye(identity, eye)?;
    let instances = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.0, 1.0],
        color: [1.0; 4],
    }])?;
    let details = MaterialDetailVertex {
        alpha_cutoff: 0.5,
        emissive_occlusion: [0.4, 0.4, 0.4, 1.0],
        ..Default::default()
    };
    let positions = [([-0.16, -0.08], 0.9), ([-1.0, 1.0], 0.7), ([0.0, 1.0], 0.3)];
    let vertices = positions
        .into_iter()
        .enumerate()
        .flat_map(|(index, (x, depth))| {
            quad(x, depth, [1.0; 4]).map(|mut vertex| {
                vertex.normal_roughness = [0.0, 0.0, 1.0, 1.5];
                vertex.view_metallic = [0.0, 0.0, 1.0, 0.0];
                if index == 1 {
                    vertex.view_metallic[1] = AlphaMode::Mask.lighting_code();
                }
                vertex
            })
        })
        .collect::<Vec<_>>();
    let mesh = VisibilityMesh::new_textured(
        vertices
            .iter()
            .map(|vertex| VisibilityMaterialVertex {
                position: vertex.clip_position[..3].try_into().unwrap(),
                color: vertex.color,
                uv: vertex.uv,
                normal_roughness: vertex.normal_roughness,
                emissive_occlusion: details.emissive_occlusion,
                surface: [0.0, 0.0, details.alpha_cutoff, 0.0],
                ..Default::default()
            })
            .collect(),
        (0..vertices.len() as u16).collect(),
    )?;
    let routes = [
        Route::Streamed {
            detailed: false,
            separate_uvs: false,
        },
        Route::Streamed {
            detailed: true,
            separate_uvs: false,
        },
        Route::Streamed {
            detailed: false,
            separate_uvs: true,
        },
        Route::Streamed {
            detailed: true,
            separate_uvs: true,
        },
        Route::Indexed,
        Route::Hdr {
            indexed: false,
            ao: false,
        },
        Route::Hdr {
            indexed: true,
            ao: false,
        },
        Route::Hdr {
            indexed: false,
            ao: true,
        },
        Route::Hdr {
            indexed: true,
            ao: true,
        },
    ];
    let pixel = |pixels: &[u8], x, y| pixels.as_chunks::<4>().0[(y * SIZE + x) as usize];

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
        println!(
            "Alpha-to-coverage on {} ({anti_aliasing:?})",
            target.adapter_name()
        );
        let gradient = target.upload_texture(TextureUpload {
            extent: Extent {
                width: 5,
                height: 1,
            },
            format: TextureFormat::Rgba8Srgb,
            mips: &[[0, 120, 128, 135, 255]
                .into_iter()
                .flat_map(|alpha| [255, 0, 0, alpha])
                .collect()],
        })?;
        let mut texel = |value| upload_texel(&mut target, TextureFormat::Rgba8Srgb, value);
        let red = texel([255, 0, 0, 255])?;
        let green = texel([0, 255, 0, 255])?;
        let blue = texel([0, 0, 255, 255])?;
        let hole = texel([255, 0, 0, 0])?;
        let black = texel([0, 0, 0, 255])?;
        let white = texel([255; 4])?;
        let mut uniforms = LightingUniforms {
            camera_matrix: identity,
            light_matrix: identity,
            sun: [0.0, 0.0, 1.0, 0.0],
            eye,
            settings: [0.0, 0.0, 3.0, 0.0],
            view_depth: [0.0, 0.0, -1.0, 2.0],
            ..bytemuck::Zeroable::zeroed()
        };
        let material_details = [details; 18];
        let material_uvs = [MaterialUvVertex::default(); 18];

        for route in routes {
            let (detailed, separate_uvs, indexed, hdr, ao) = match route {
                Route::Streamed {
                    detailed,
                    separate_uvs,
                } => (detailed, separate_uvs, false, false, false),
                Route::Indexed => (true, true, true, false, false),
                Route::Hdr { indexed, ao } => (true, true, indexed, true, ao),
            };
            uniforms.ao = if ao {
                AoUniform {
                    settings: [0.75, 1.0, 0.0, 0.0],
                }
            } else {
                AoUniform::default()
            };
            let visibility = indexed.then(|| VisibilityFrame::with_mesh(view, &mesh, &instances));
            let draw = |target: &mut VulkanOffscreen, alpha_mode, alpha_texture, uniforms| {
                let draws = std::array::from_fn::<_, 3, _>(|index| {
                    let base_color = [green, alpha_texture, blue][index];
                    let texture = if detailed {
                        DrawTexture::DetailedMaterial {
                            base_color,
                            metallic_roughness: white,
                            normal: white,
                            occlusion: if hdr { black } else { white },
                            emissive: if hdr {
                                [green, red, blue][index]
                            } else {
                                black
                            },
                            samplers: [TextureSampler::default(); 5],
                            separate_uvs,
                        }
                    } else {
                        DrawTexture::Material {
                            base_color,
                            metallic_roughness: white,
                            samplers: [TextureSampler::default(); 2],
                            separate_uvs,
                        }
                    };
                    Draw {
                        first_vertex: index as u32 * 6,
                        vertex_count: 6,
                        texture: Some(texture),
                        alpha: if index == 1 {
                            alpha_mode
                        } else {
                            AlphaMode::Opaque
                        },
                    }
                });
                target.draw_rgba8(Frame {
                    clear: [0.0, 0.0, 0.0, 1.0],
                    vertices: if indexed { &[] } else { &vertices },
                    material_details: if indexed { &[] } else { &material_details },
                    material_uvs: if indexed || !separate_uvs {
                        &[]
                    } else {
                        &material_uvs
                    },
                    draws: &draws,
                    lighting: hdr.then_some(LightingFrame {
                        radiance_3d: None,
                        environment: None,
                        material_decals: None,
                        vertices: &[],
                        uniforms,
                    }),
                    project_surfaces: &[],
                    terrain: None,
                    radiance_2d: None,
                    visibility,
                })
            };
            let covered = draw(&mut target, AlphaMode::Coverage, gradient, uniforms)?;
            let mask = draw(&mut target, AlphaMode::Mask, gradient, uniforms)?;
            let full = draw(&mut target, AlphaMode::Mask, red, uniforms)?;
            let empty = draw(&mut target, AlphaMode::Mask, hole, uniforms)?;
            assert_ne!(full, empty, "{route:?}");
            let probes = [8, 24, 40, 56, 72].map(|x| pixel(&covered, x, 20));
            println!("{route:?} alpha steps {probes:?}");
            if anti_aliasing == AntiAliasing::Msaa4x {
                assert_ne!(covered, mask, "{route:?}");
                for (n, x) in [8, 24, 40, 56, 72].into_iter().enumerate() {
                    let near = pixel(&full, x, 20);
                    let far = pixel(&empty, x, 20);
                    let near_red = srgb_to_linear(near[0]);
                    let far_red = srgb_to_linear(far[0]);
                    let red = srgb_to_linear(probes[n][0]);
                    let fraction = (((red - far_red) / (near_red - far_red)) * 4.0).round() / 4.0;
                    assert!(
                        (fraction - n as f32 / 4.0).abs() <= 0.25,
                        "{route:?} at {x} fraction {fraction}"
                    );
                    if n == 0 || n == 4 {
                        assert_eq!(fraction, n as f32 / 4.0, "{route:?} at {x}");
                    } else if n == 2 {
                        assert!((0.25..=0.75).contains(&fraction), "{route:?} at {x}");
                    }
                    for channel in 0..3 {
                        let mixed = srgb_to_linear(near[channel]) * fraction
                            + srgb_to_linear(far[channel]) * (1.0 - fraction);
                        let error = (srgb_to_linear(probes[n][channel]) - mixed).abs();
                        assert!(
                            error < 0.012,
                            "{route:?} at {x} channel {channel}: {:?}",
                            probes[n]
                        );
                    }
                }
                assert_eq!(
                    pixel(&covered, 34, 20),
                    pixel(&empty, 34, 20),
                    "{route:?} blocker"
                );
                assert_eq!(
                    pixel(&covered, 34, 20),
                    pixel(&full, 34, 20),
                    "{route:?} blocker"
                );
                assert!(
                    probes.iter().all(|probe| probe[3] == 255),
                    "{route:?} opaque alpha"
                );
                if indexed && !ao {
                    let resized = vk::Extent2D {
                        width: SIZE + 20,
                        height: SIZE + 8,
                    };
                    resize_output(&mut target, resized)?;
                    let image = draw(&mut target, AlphaMode::Coverage, gradient, uniforms)?;
                    assert_eq!(image.len(), (resized.width * resized.height * 4) as usize);
                    let center = (20 * resized.width + resized.width / 2) as usize;
                    let [red, _, blue, alpha] = image.as_chunks::<4>().0[center];
                    println!("{route:?} resized center {:?}", [red, blue, alpha]);
                    assert!(red > 70 && blue > 70 && alpha == 255, "{route:?} resized");
                    resize_output(
                        &mut target,
                        vk::Extent2D {
                            width: SIZE,
                            height: SIZE,
                        },
                    )?;
                }
            } else {
                assert_eq!(covered, mask, "{route:?} single-sample cutoff");
            }
            assert_eq!(
                draw(&mut target, AlphaMode::Coverage, gradient, uniforms)?,
                covered
            );

            if hdr && !ao {
                let mut shadow = uniforms;
                shadow.settings[2] = 1.0;
                for cascades in [
                    ShadowCascadeUniform::default(),
                    ShadowCascadeUniform {
                        far_matrix: identity,
                        depth: [1.9, 2.1, 3.2, 4.0],
                        bias: [0.001, 0.001, 0.0, 0.0],
                    },
                ] {
                    shadow.shadow_cascades = cascades;
                    let cutoff_shadow = draw(&mut target, AlphaMode::Mask, gradient, shadow)?;
                    assert_ne!(
                        cutoff_shadow,
                        draw(&mut target, AlphaMode::Mask, hole, shadow)?
                    );
                    assert_eq!(
                        draw(&mut target, AlphaMode::Coverage, gradient, shadow)?,
                        cutoff_shadow
                    );
                }
            }
        }
    }
    Ok(())
}

fn srgb_to_linear(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}
