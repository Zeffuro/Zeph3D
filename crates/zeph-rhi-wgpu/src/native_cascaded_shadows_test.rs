use anyhow::Result;
use glam::{Mat4, Vec3};
use zeph_rhi::{
    AntiAliasing, Extent, Frame, LightingFrame, LightingUniforms, LightingVertex, Options,
    ShadowCascadeUniform,
};

use crate::{WgpuOffscreen, WgpuViewport, gpu_errors};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_single_map_directional_shadows_keep_terrain_clear_and_contact_shadows() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let extent = Extent {
        width: 127,
        height: 113,
    };
    let mut offscreen = WgpuOffscreen::new_with_options(
        extent,
        Options {
            validation: true,
            ..Default::default()
        },
    )?;
    let camera = Mat4::orthographic_rh(-5.0, 5.0, -5.0, 5.0, 20.0, 0.1)
        * Mat4::look_to_rh(10.0 * Vec3::Y, -Vec3::Y, -Vec3::Z);
    let (sun_x, sun_z) = (-0.78_f32).sin_cos();
    let sun = Vec3::new(sun_x, 1.0, sun_z).normalize();
    let pixel = |pixels: &[u8], x: usize, y: usize| {
        pixels.as_chunks::<4>().0[y * extent.width as usize + x]
    };

    for slope in [0.0, 0.18] {
        let terrain_normal = Vec3::new(0.0, 1.0, -slope).normalize();
        let terrain = |x, z| Vec3::new(x, slope * z, z);
        let quad = |corners: [Vec3; 4], normal: Vec3| {
            [0, 1, 2, 0, 2, 3].map(|index| LightingVertex {
                position: corners[index].to_array(),
                normal: normal.to_array(),
                albedo_metallic: [0.65, 0.65, 0.65, 0.0],
                roughness: 0.65,
                emission: 0.0,
            })
        };
        let ground = quad(
            [
                terrain(-8.0, -8.0),
                terrain(-8.0, 8.0),
                terrain(8.0, 8.0),
                terrain(8.0, -8.0),
            ],
            terrain_normal,
        );
        // The top-down camera sees the touching wall edge-on, exposing its shadow on the ground.
        let wall_start = terrain(0.0, -0.75);
        let wall_end = terrain(0.0, 0.75);
        let wall = quad(
            [
                wall_start,
                wall_end,
                wall_end + 1.25 * Vec3::Y,
                wall_start + 1.25 * Vec3::Y,
            ],
            -Vec3::X,
        );
        let vertices = [ground, wall].concat();
        let (min, max) = vertices.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(min, max), vertex| {
                let position = Vec3::from_array(vertex.position);
                (min.min(position), max.max(position))
            },
        );
        let center = (min + max) * 0.5;
        let half = ((max - min) * 0.5).length() * 1.02;
        let light = Mat4::orthographic_rh(-half, half, -half, half, 2.0 * half + 2.0, 0.1)
            * Mat4::look_to_rh(center + sun * (half + 1.0), -sun, Vec3::Y);
        let frame = |disable_shadows| Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &[],
            lighting: Some(LightingFrame {
                vertices: &vertices,
                uniforms: LightingUniforms {
                    camera_matrix: camera.to_cols_array_2d(),
                    light_matrix: light.to_cols_array_2d(),
                    eye: Vec3::Y.extend(1.0).to_array(),
                    sun: sun.extend(4.0).to_array(),
                    local_light_count: [0, u32::from(disable_shadows), 0, 0],
                    ..bytemuck::Zeroable::zeroed()
                },
                environment: None,
                radiance_3d: None,
                material_decals: None,
            }),
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        let unshadowed = offscreen.draw_rgba8(frame(true))?;
        let shadowed = offscreen.draw_rgba8(frame(false))?;
        for y in 51..56 {
            for x in 68..71 {
                let lit = pixel(&unshadowed, x, y)[0];
                let shadow = pixel(&shadowed, x, y)[0];
                assert!(
                    lit.saturating_sub(shadow) >= 20,
                    "terrain slope {slope}, contact ({x}, {y}): lit {lit}, shadowed {shadow}"
                );
            }
        }
        for y in 22..45 {
            for x in 20..45 {
                let lit = pixel(&unshadowed, x, y);
                let shadow = pixel(&shadowed, x, y);
                assert!(
                    lit[0] > 100
                        && (0..3).all(|channel| lit[channel].abs_diff(shadow[channel]) <= 1),
                    "terrain slope {slope}, clear ground ({x}, {y}): lit {lit:?}, shadowed {shadow:?}"
                );
            }
        }
    }
    println!("{}", offscreen.adapter_name());
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_cascaded_shadow_filters_resolve_subtexel_edges() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut offscreen = WgpuOffscreen::new_with_options(
        Extent {
            width: 64,
            height: 64,
        },
        Options {
            validation: true,
            ..Default::default()
        },
    )?;
    let quad = |end, z| {
        let corners = [[-1.0, -1.0], [end, -1.0], [end, end], [-1.0, end]];
        [0, 1, 2, 0, 2, 3].map(|i| LightingVertex {
            position: [corners[i][0], corners[i][1], z],
            normal: Vec3::Z.to_array(),
            ..Default::default()
        })
    };
    let vertices = [quad(1.0, 0.25), quad(0.0, 0.375)].concat();
    // Hide the caster in the camera while its shadow covers the lower-left quadrant.
    let mut camera = Mat4::IDENTITY.to_cols_array_2d();
    camera[2][0] = 16.0;
    camera[3][0] = -4.0;
    // Eight screen pixels per shadow texel, independent of atlas resolution.
    let scale = 8.0 / zeph_rhi::cascade_tile_size() as f32;
    let light = Mat4::from_scale(Vec3::new(scale, scale, 1.0)).to_cols_array_2d();
    for (depth, channel) in [(2.0, 1), (8.0, 2)] {
        let mut render = |filter| -> Result<[[u8; 32]; 2]> {
            let pixels = offscreen.draw_rgba8(Frame {
                clear: [0.0, 0.0, 0.0, 1.0],
                vertices: &[],
                material_details: &[],
                material_uvs: &[],
                draws: &[],
                lighting: Some(LightingFrame {
                    vertices: &vertices,
                    uniforms: LightingUniforms {
                        camera_matrix: camera,
                        light_matrix: light,
                        eye: Vec3::Z.extend(1.0).to_array(),
                        sun: Vec3::Z.extend(1.0).to_array(),
                        settings: [0.0, 0.0, 11.0, 0.0],
                        view_depth: [0.0, 0.0, -1.0, depth],
                        shadow_cascades: ShadowCascadeUniform {
                            far_matrix: light,
                            depth: [3.0, 4.0, 9.0, 10.0],
                            bias: [0.001, 0.001, filter, 0.0],
                        },
                        ..bytemuck::Zeroable::zeroed()
                    },
                    environment: None,
                    radiance_3d: None,
                    material_decals: None,
                }),
                project_surfaces: &[],
                terrain: None,
                radiance_2d: None,
                visibility: None,
            })?;
            let sample = |x: usize, y: usize| pixels[4 * (64 * y + x) + channel];
            Ok([
                std::array::from_fn(|i| sample(16 + i, 48)),
                std::array::from_fn(|i| sample(15, 47 - i)),
            ])
        };
        let legacy = render(0.0)?;
        let tent = render(1.0)?;
        let bilinear = render(2.0)?;
        assert_eq!(render(0.0)?, legacy);
        for axis in 0..2 {
            let dark = legacy[axis][0];
            let lit = legacy[axis][31];
            assert!(lit.saturating_sub(dark) > 35, "{depth} {axis}: {legacy:?}");
            for (name, edge, margin, steps) in [
                ("box", legacy[axis], 8, 3),
                ("tent", tent[axis], 8, 17),
                ("bilinear", bilinear[axis], 12, 9),
            ] {
                assert!(
                    edge[..margin].iter().all(|&v| v == dark)
                        && edge[32 - margin..].iter().all(|&v| v == lit)
                        && edge.is_sorted()
                        && edge.windows(2).filter(|p| p[0] != p[1]).count() == steps,
                    "{name} depth {depth}, axis {axis}: {edge:?}"
                );
            }
        }
    }
    println!("{}", offscreen.adapter_name());
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_cascaded_shadow_atlas_survives_scene_switch_and_viewport_resize() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let extent = Extent {
        width: 83,
        height: 45,
    };
    let mut offscreen = WgpuOffscreen::new_with_options(
        extent,
        Options {
            validation: true,
            anti_aliasing: AntiAliasing::Msaa4x,
            ..Default::default()
        },
    )?;
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let mut far_matrix = identity;
    far_matrix[3][2] = 0.5;
    let vertices = [[-0.8, -0.8], [0.8, -0.8], [0.8, 0.8], [-0.8, 0.8]];
    let vertices = [0, 1, 2, 0, 2, 3].map(|i| LightingVertex {
        position: [vertices[i][0], vertices[i][1], 0.25],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [1.0, 1.0, 1.0, 0.0],
        roughness: 0.5,
        emission: 0.0,
    });
    let base = LightingUniforms {
        camera_matrix: identity,
        light_matrix: identity,
        eye: [0.0, 0.0, 8.0, 1.0],
        sun: [0.0, 0.0, 1.0, 1.0],
        settings: [0.0, 0.0, 1.0, 0.0],
        local_light_count: [0; 4],
        local_lights: Default::default(),
        fog: Default::default(),
        bloom: [0.0; 4],
        grade: Default::default(),
        ao: Default::default(),
        view_depth: [0.0, 0.0, -1.0, 8.0],
        height_fog: Default::default(),
        shadow_cascades: Default::default(),
        local_shadows: Default::default(),
        sky_matrix: Default::default(),
        environment_irradiance: Default::default(),
        grade_ranges: Default::default(),
        screen_edges: Default::default(),
    };
    let cascaded = LightingUniforms {
        shadow_cascades: ShadowCascadeUniform {
            far_matrix,
            depth: [3.0, 4.0, 9.0, 10.0],
            bias: [0.001, 0.001, 0.0, 0.0],
        },
        ..base
    };
    let empty = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let frame = |uniforms| Frame {
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            vertices: &vertices,
            uniforms,
        }),
        ..empty
    };
    let pixel = |pixels: &[u8], x: usize, y: usize| {
        pixels.as_chunks::<4>().0[y * extent.width as usize + x]
    };
    let baseline = offscreen.draw_rgba8(frame(base))?;
    let atlas = offscreen.draw_rgba8(frame(cascaded))?;
    let near = pixel(&atlas, 20, 22);
    let far = pixel(&atlas, 62, 22);
    assert!(
        matches!(near, [136..=138, 136..=138, 136..=138, 255]),
        "{near:?}"
    );
    assert!(
        matches!(far, [224..=225, 224..=225, 224..=225, 255]),
        "{far:?}"
    );
    assert_eq!(pixel(&baseline, 41, 22), near);
    assert_eq!(offscreen.draw_rgba8(empty)?[0..4], [0, 0, 0, 255]);
    assert_eq!(offscreen.draw_rgba8(frame(base))?, baseline);
    assert_eq!(offscreen.draw_rgba8(frame(cascaded))?, atlas);

    let caster = vertices.map(|mut vertex| {
        vertex.position[2] = 0.375;
        vertex
    });
    let occluded = [vertices, caster].concat();
    for (depth, channel) in [(2.0, 1), (8.0, 2)] {
        let mut diagnostic = cascaded;
        diagnostic.settings[2] = 11.0;
        diagnostic.view_depth[3] = depth;
        // Shift the caster away from the receiver in the camera view only.
        diagnostic.camera_matrix[2][0] = 8.0;
        diagnostic.camera_matrix[3][0] = -2.0;
        let shadowed = offscreen.draw_rgba8(Frame {
            lighting: Some(LightingFrame {
                environment: None,
                radiance_3d: None,
                material_decals: None,
                vertices: &occluded,
                uniforms: diagnostic,
            }),
            ..empty
        })?;
        let lit = offscreen.draw_rgba8(frame(diagnostic))?;
        let shadowed = pixel(&shadowed, 41, 22);
        let lit = pixel(&lit, 41, 22);
        assert!(
            shadowed[channel].saturating_add(35) < lit[channel],
            "depth {depth} shadowed {shadowed:?}, lit {lit:?}"
        );
    }

    let render = &offscreen.render;
    let mut viewport = WgpuViewport::new_with_anti_aliasing(
        &render.adapter,
        &render.device,
        &render.queue,
        extent,
        offscreen.anti_aliasing(),
    )?;
    let first = gpu_errors(
        &render.device,
        "submitting initial cascaded viewport",
        || viewport.draw_with_diagnostics(frame(cascaded), 1),
    )??;
    assert_eq!(first.shadow_cascades, 2);
    assert_eq!(first.draw_calls, 4);
    assert_eq!(first.vertices, Some(21));
    assert_eq!(
        first.passes,
        ["Directional shadow", "HDR shade", "HDR resolve"]
    );
    assert!(viewport.resize(Extent {
        width: 55,
        height: 31,
    })?);
    let (baseline, resized, without_lighting) =
        gpu_errors(&render.device, "submitting resized shadow viewport", || {
            Ok::<_, anyhow::Error>((
                viewport.draw_with_diagnostics(frame(base), 2)?,
                viewport.draw_with_diagnostics(frame(cascaded), 3)?,
                viewport.draw_with_diagnostics(empty, 4)?,
            ))
        })??;
    assert_eq!(baseline.shadow_cascades, 1);
    assert_eq!(baseline.draw_calls, 3);
    assert_eq!(baseline.vertices, Some(15));
    assert_eq!(resized.shadow_cascades, first.shadow_cascades);
    assert_eq!(resized.draw_calls, first.draw_calls);
    assert_eq!(resized.vertices, first.vertices);
    assert_eq!(without_lighting.shadow_cascades, 0);
    println!(
        "{} effective {}, near {near:?}, far {far:?}",
        offscreen.adapter_name(),
        offscreen.anti_aliasing().as_str(),
    );
    Ok(())
}
