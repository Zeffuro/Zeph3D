use super::{
    AlphaMode, AntiAliasing, AoUniform, Draw, DrawTexture, Frame, LightingFrame, LightingUniforms,
    LightingVertex, MaterialDetailVertex, MaterialUvVertex, Options, Result, SIZE, Vertex,
    WgpuOffscreen, material_draw, pixel, quad, resolved, upload,
};
use zeph_rhi::{Extent, TextureFormat, TextureUpload};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_hdr_particles_and_overlay_preserve_draw_order_and_output() -> Result<()> {
    check_at_each_aa(check_composition)
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_hdr_world_guides_preserve_depth_and_lighting_views() -> Result<()> {
    check_at_each_aa(|target| check_world_guides(target, false))
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_hdr_world_sprites_interleave_with_material_draws() -> Result<()> {
    check_at_each_aa(|target| check_world_guides(target, true))
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_hdr_world_sprite_cutout_preserves_depth_and_atlas_mip() -> Result<()> {
    check_at_each_aa(|target| {
        let cel = [[255, 0, 0, 127], [255, 0, 0, 128], [0, 0, 255, 255]];
        let full = upload(target, &cel)?;
        let rear = upload(target, &[[0, 255, 0, 255]])?;
        let neighbor = [255, 0, 255, 255];
        let texels = [cel[0], cel[1], cel[2], neighbor];
        let mut mips = vec![(0..64 * 64).flat_map(|i| texels[(i % 64) / 16]).collect()];
        mips.extend((0..6).rev().map(|level| neighbor.repeat(1 << (2 * level))));
        let atlas = target.upload_texture(TextureUpload {
            extent: Extent {
                width: 64,
                height: 64,
            },
            format: TextureFormat::Rgba8Unorm,
            mips: &mips,
        })?;
        let sprite = |z, u_scale| {
            quad([-0.5, -0.25], z).map(|[x, y, z, u]| Vertex {
                clip_position: [x, y, z, 1.0],
                color: [1.0; 4],
                uv: [u * u_scale, 0.5],
                ..Default::default()
            })
        };
        let mut uniforms: LightingUniforms = bytemuck::Zeroable::zeroed();
        let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
        uniforms.camera_matrix = identity;
        uniforms.light_matrix = identity;
        uniforms.sun[2] = 1.0;
        uniforms.view_depth = [0.0, 0.0, -1.0, 2.0];
        let tone = resolved(1.0);
        let cutout = [[0, tone, 0, 255], [tone, 0, 0, 255], [0, 0, tone, 255]];
        for (texture, u_scale, expected) in [
            (DrawTexture::WorldCutoutSprite(full), 1.0, cutout),
            (DrawTexture::WorldAtlasSprite(atlas), 0.75, cutout),
            (
                DrawTexture::WorldCutoutSprite(atlas),
                0.75,
                [[tone, 0, tone, 255]; 3],
            ),
        ] {
            let vertices = [sprite(0.75, u_scale), sprite(0.5, 1.0)].concat();
            let draws = [(0, texture), (6, DrawTexture::WorldSprite(rear))].map(
                |(first_vertex, texture)| Draw {
                    first_vertex,
                    vertex_count: 6,
                    texture: Some(texture),
                    alpha: AlphaMode::Opaque,
                },
            );
            let pixels = target.draw_rgba8(Frame {
                clear: [0.0, 0.0, 0.0, 1.0],
                vertices: &vertices,
                material_details: &[],
                material_uvs: &[],
                draws: &draws,
                lighting: Some(LightingFrame {
                    vertices: &[],
                    uniforms,
                    environment: None,
                    radiance_3d: None,
                    material_decals: None,
                }),
                project_surfaces: &[],
                terrain: None,
                radiance_2d: None,
                visibility: None,
            })?;
            assert_eq!(
                [25, 29, 33].map(|x| pixel(&pixels, x)),
                expected,
                "{texture:?}"
            );
        }
        Ok(())
    })
}

fn check_at_each_aa(check: fn(&mut WgpuOffscreen) -> Result<()>) -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = WgpuOffscreen::new_with_options(
            SIZE,
            Options {
                anti_aliasing,
                validation: true,
                gpu_timing: true,
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        println!(
            "{} effective {}",
            target.adapter_name(),
            anti_aliasing.as_str()
        );
        check(&mut target)?;
    }
    Ok(())
}

fn check_world_guides(target: &mut WgpuOffscreen, textured: bool) -> Result<()> {
    let black = upload(target, &[[0, 0, 0, 255]])?;
    let blue = upload(target, &[[0, 0, 255, 255]])?;
    let cutout = upload(target, &[[0, 0, 0, 255], [0, 0, 0, 0]])?;
    let glass = upload(target, &[[0, 0, 0, 128]])?;
    let billboard = if textured {
        Some(DrawTexture::WorldSprite(upload(target, &[[255; 4]])?))
    } else {
        None
    };
    let legacy = quad([-0.95, -0.65], 0.75).map(|[x, y, z, _]| LightingVertex {
        position: [x, y, z],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.0, 0.0, 1.0, 0.0],
        roughness: 0.5,
        emission: 1.0,
    });
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let mut lighting = LightingFrame {
        environment: None,
        radiance_3d: None,
        material_decals: None,
        vertices: &legacy,
        uniforms: LightingUniforms {
            camera_matrix: identity,
            light_matrix: identity,
            eye: [0.0, 0.0, 1.0, 1.0],
            sun: [0.0, 0.0, 1.0, 0.0],
            settings: [2.0, 0.0, 0.0, 0.0],
            ao: AoUniform {
                settings: [1.0, 1.0, 0.0, 0.0],
            },
            view_depth: [0.0, 0.0, -1.0, 8.0],
            ..bytemuck::Zeroable::zeroed()
        },
    };
    let material = |bounds, z, alpha: AlphaMode| {
        quad(bounds, z).map(|[x, y, z, u]| Vertex {
            clip_position: [x, y, z, 1.0],
            color: [0.0, 0.0, 0.0, 1.0],
            uv: [u, 0.5],
            normal_roughness: [0.0, 0.0, 1.0, 1.5],
            view_metallic: [1.0, alpha.lighting_code(), 0.0, 0.0],
        })
    };
    let particle = |bounds, z, color| {
        quad(bounds, z).map(|[x, y, z, _]| Vertex {
            clip_position: [x, y, z, 1.0],
            color,
            uv: [0.5; 2],
            normal_roughness: [x, y, z, 0.0],
            ..Default::default()
        })
    };
    let mut guide = quad([-0.95, 0.95], 0.55).map(|[x, y, z, _]| Vertex {
        clip_position: [2.0 * x, 2.0 * y, 2.0 * z, 2.0],
        color: [0.0, 0.5, 0.0, 1.0],
        ..Default::default()
    });
    for triangle in guide.as_chunks_mut::<3>().0 {
        triangle.swap(1, 2);
    }
    let mut guide_draw = Draw {
        first_vertex: 0,
        vertex_count: 6,
        texture: Some(DrawTexture::WorldGuide),
        alpha: AlphaMode::Opaque,
    };
    let guide_only = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &guide,
        material_details: &[],
        material_uvs: &[],
        draws: &[guide_draw],
        lighting: Some(LightingFrame {
            environment: None,
            vertices: &[],
            ..lighting
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let guide_color = [0, resolved(2.0), 0, 255];
    assert_eq!(pixel(&target.draw_rgba8(guide_only)?, 35), guide_color);

    let vertices = [
        material([-0.60, -0.20], 0.75, AlphaMode::Mask),
        material([-0.15, 0.85], 0.625, AlphaMode::Blend),
        particle([0.55, 0.85], 0.725, [1.0, 0.0, 0.0, 0.5]),
        particle([0.25, 0.85], 0.4, [1.0, 0.0, 0.0, 0.5]),
        guide,
    ]
    .concat();
    guide_draw.first_vertex = 24;
    let particle_draw = |first_vertex| Draw {
        first_vertex,
        vertex_count: 6,
        texture: billboard,
        alpha: AlphaMode::Blend,
    };
    let mask_draw = material_draw(0, AlphaMode::Mask, cutout, black, blue);
    let glass_draw = material_draw(6, AlphaMode::Blend, glass, black, blue);
    let draws = [
        mask_draw,
        guide_draw,
        particle_draw(18),
        glass_draw,
        particle_draw(12),
    ];
    let frame = Frame {
        vertices: &vertices,
        material_details: &[MaterialDetailVertex {
            emissive_occlusion: [1.0; 4],
            alpha_cutoff: 0.5,
            ..Default::default()
        }; 12],
        material_uvs: &[MaterialUvVertex::default(); 12],
        draws: &draws,
        lighting: Some(lighting),
        ..guide_only
    };
    let without_guide = Frame {
        vertices: &vertices[..24],
        draws: &[mask_draw, particle_draw(18), glass_draw, particle_draw(12)],
        ..frame
    };
    let image = target.draw_rgba8(frame)?;
    let reference = target.draw_rgba8(without_guide)?;
    for x in [5, 24] {
        assert_eq!(
            pixel(&image, x),
            pixel(&reference, x),
            "occluded guide at {x}"
        );
    }
    assert_eq!(pixel(&image, 34), guide_color);
    let alpha = 128.0 / 255.0;
    let glass_color = [0, resolved(2.0 * (1.0 - alpha)), resolved(4.0 * alpha), 255];
    for (x, expected) in [
        (57, glass_color),
        (68, glass_color),
        (
            84,
            [
                resolved(2.0),
                resolved(1.0 - alpha),
                resolved(2.0 * alpha),
                255,
            ],
        ),
    ] {
        let actual = pixel(&image, x);
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(&a, b)| a.abs_diff(b) <= 1),
            "guide and transparency at {x}: {actual:?} != {expected:?}"
        );
    }
    assert_eq!(pixel(&image, 91), guide_color);

    lighting.uniforms.bloom = [0.125, 1.0, 0.0, 0.0];
    for mode in [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0] {
        lighting.uniforms.settings[2] = mode;
        let with = target.draw_rgba8(Frame {
            lighting: Some(lighting),
            ..frame
        })?;
        let without = target.draw_rgba8(Frame {
            lighting: Some(lighting),
            ..without_guide
        })?;
        if matches!(mode, 3.0 | 7.0 | 8.0) {
            assert_ne!(
                pixel(&with, 91),
                pixel(&without, 91),
                "guide in view {mode}"
            );
        } else {
            assert!(with == without, "guide affected diagnostic view {mode}");
        }
    }
    Ok(())
}

fn check_composition(target: &mut WgpuOffscreen) -> Result<()> {
    let translucent = upload(target, &[[0, 0, 0, 128]])?;
    let blue = upload(target, &[[0, 0, 255, 255]])?;
    let glyph = upload(target, &[[255, 255, 255, 0], [255, 255, 255, 255]])?;
    let legacy = quad([-0.9, -0.6], 0.75).map(|[x, y, z, _]| LightingVertex {
        position: [x, y, z],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.0, 0.0, 1.0, 0.0],
        roughness: 0.5,
        emission: 1.0,
    });
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let uniforms = LightingUniforms {
        camera_matrix: identity,
        light_matrix: identity,
        eye: [0.0, 0.0, 1.0, 1.0],
        sun: [0.0, 0.0, 1.0, 0.0],
        settings: [2.0, 0.0, 0.0, 0.0],
        ao: AoUniform {
            settings: [1.0, 1.0, 0.0, 0.0],
        },
        ..bytemuck::Zeroable::zeroed()
    };
    let material = |z| {
        quad([-0.4, 0.95], z).map(|[x, y, z, _]| Vertex {
            clip_position: [x, y, z, 1.0],
            color: [0.0, 0.0, 0.0, 1.0],
            normal_roughness: [0.0, 0.0, 1.0, 1.5],
            view_metallic: [1.0, AlphaMode::Blend.lighting_code(), 0.0, 0.0],
            ..Default::default()
        })
    };
    let particle = |z, color| {
        quad([-0.9, 0.95], z).map(|[x, y, z, _]| Vertex {
            clip_position: [x, y, z, 1.0],
            color,
            uv: [0.5; 2],
            normal_roughness: [x, y, z, 0.0],
            ..Default::default()
        })
    };
    let overlay = |color| {
        quad([0.6, 0.95], 0.05).map(|[x, y, z, u]| Vertex {
            clip_position: [x, y, z, 1.0],
            color,
            uv: [u, 0.5],
            ..Default::default()
        })
    };
    let vertices = [
        material(0.5),
        material(0.3),
        particle(0.65, [1.0, 0.0, 0.0, 0.5]),
        particle(0.4, [0.0, 1.0, 0.0, 0.5]),
        overlay([0.25, 0.0, 0.0, 1.0]),
        overlay([0.0, 0.25, 0.0, 1.0]),
    ]
    .concat();
    let simple = |first_vertex, alpha, texture| Draw {
        first_vertex,
        vertex_count: 6,
        texture,
        alpha,
    };
    let draws = [
        simple(12, AlphaMode::Blend, None),
        material_draw(0, AlphaMode::Blend, translucent, translucent, blue),
        simple(18, AlphaMode::Blend, None),
        material_draw(6, AlphaMode::Blend, translucent, translucent, blue),
        simple(24, AlphaMode::Opaque, None),
        simple(30, AlphaMode::Opaque, Some(DrawTexture::Sprite(glyph))),
    ];
    let frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &vertices,
        material_details: &[MaterialDetailVertex {
            emissive_occlusion: [1.0; 4],
            ..Default::default()
        }; 12],
        material_uvs: &[MaterialUvVertex::default(); 12],
        draws: &draws,
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            vertices: &legacy,
            uniforms,
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let image = target.draw_rgba8(frame)?;
    let alpha = 128.0 / 255.0;
    let remaining = 1.0 - alpha;
    let expected = [
        resolved(remaining * remaining),
        resolved(2.0 * remaining),
        resolved(4.0 * alpha * (1.0 + 0.5 * remaining)),
        255,
    ];
    let blend = pixel(&image, 48);
    assert!(
        blend.iter().zip(expected).all(|(&a, b)| a.abs_diff(b) <= 1),
        "{blend:?} != {expected:?}"
    );
    let material_draws = [draws[1], draws[3]];
    let materials = Frame {
        vertices: &vertices[..12],
        draws: &material_draws,
        ..frame
    };
    assert_eq!(pixel(&image, 10), pixel(&target.draw_rgba8(materials)?, 10));
    assert_eq!(pixel(&image, 78), [137, 0, 0, 255]);
    assert_eq!(pixel(&image, 91), [0, 137, 0, 255]);

    let mut ungraded = frame;
    ungraded.lighting.as_mut().unwrap().uniforms.settings = [-2.0, 0.0, 8.0, 0.0];
    let ungraded = target.draw_rgba8(ungraded)?;
    assert_ne!(pixel(&ungraded, 48), blend);
    for probe in [78, 91] {
        assert_eq!(pixel(&ungraded, probe), pixel(&image, probe));
    }

    let mut diagnostic = frame;
    diagnostic.lighting.as_mut().unwrap().uniforms.settings[2] = 2.0;
    let debug = target.draw_rgba8(diagnostic)?;
    let reference = target.draw_rgba8(Frame {
        lighting: diagnostic.lighting,
        ..materials
    })?;
    assert_eq!(debug, reference);
    target.unload_texture(glyph)?;
    let error = target.draw_rgba8(diagnostic).unwrap_err();
    assert!(error.to_string().contains("invalid wgpu texture handle"));
    Ok(())
}
