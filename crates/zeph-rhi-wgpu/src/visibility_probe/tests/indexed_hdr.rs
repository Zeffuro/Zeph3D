use bytemuck::Zeroable;
use zeph_rhi::{
    AlphaMode, AoUniform, Draw, DrawTexture, LightingFrame, LightingUniforms, LocalLightUniform,
    ShadowCascadeUniform, TextureFilter, TextureFormat, TextureSampler, TextureUpload,
    VisibilityMaterialVertex,
};

use super::*;
use crate::WgpuViewport;

const SIZE: Extent = Extent {
    width: 96,
    height: 48,
};
const MATERIAL: [u8; 8] = [255, 255, 255, 255, 255, 255, 255, 0];

#[test]
#[ignore = "requires native wgpu"]
fn native_indexed_hdr_composes_screen_overlay_after_resolve() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mesh = mesh()?;
    let instances = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0.6, 0.0, 0.25, 1.0],
        color: [1., 1., 1., 0.],
    }])?;
    let uniforms = lighting();
    let view = VisibilityView::with_eye(uniforms.camera_matrix, uniforms.eye)?;
    let baseline = indexed_frame(view, &mesh, &instances);
    let vertices = [[-0.4, -0.5], [0.4, -0.5], [0.0, 0.5]].map(|[x, y]| zeph_rhi::Vertex {
        clip_position: [x, y, 0.5, 1.0],
        color: [1.0, 0.0, 0.0, 1.0],
        ..Default::default()
    });
    let overlay = [Draw {
        first_vertex: 0,
        vertex_count: 3,
        alpha: AlphaMode::Opaque,
        texture: Some(DrawTexture::ScreenOverlay(None)),
    }];
    for aa in [AntiAliasing::Off, AntiAliasing::Fxaa, AntiAliasing::Msaa4x] {
        let mut target = WgpuOffscreen::new_with_options(
            SIZE,
            Options {
                gpu_timing: false,
                validation: true,
                anti_aliasing: aa,
            },
        )?;
        let draws = draws(|texture| target.upload_texture(texture))?;
        let frame = Frame {
            draws: &draws,
            lighting: Some(LightingFrame {
                environment: None,
                radiance_3d: None,
                material_decals: None,
                vertices: &[],
                uniforms,
            }),
            ..baseline
        };
        let original = target.draw_rgba8(frame)?;
        let composited = target.draw_rgba8(Frame {
            vertices: &vertices,
            visibility: frame
                .visibility
                .map(|batch| batch.with_overlay_draws(&overlay)),
            ..frame
        })?;
        assert_eq!(pixel(&composited, 48), [255, 0, 0, 255]);
        assert_ne!(pixel(&original, 48), pixel(&composited, 48));
        assert_eq!(pixel(&original, 10), pixel(&composited, 10));
        assert_eq!(target.draw_rgba8(frame)?, original);
        println!("{} {aa:?}", target.adapter_name());
    }
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu GPU with indirect draw and compute timestamps"]
fn native_indexed_hdr_preserves_culled_casters_and_matches_cpu() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mesh = mesh()?;
    let instances = ResidentVisibilityInstances::new(vec![
        VisibilityInstance {
            center_half_size: [0.6, 0.0, 0.25, 1.0],
            color: [1., 1., 1., 0.],
        },
        VisibilityInstance {
            center_half_size: [-0.15, 0.0, 0.85, 0.25],
            color: [1.; 4],
        },
    ])?;
    let receiver = ResidentVisibilityInstances::new(instances.as_slice()[..1].to_vec())?;
    let mut expanded = instances.as_slice().to_vec();
    expanded.extend(
        [VisibilityInstance {
            center_half_size: [10., 0., 0.5, 0.25],
            color: [1.; 4],
        }; 8],
    );
    let expanded = ResidentVisibilityInstances::new(expanded)?;
    let mut replaced = expanded.as_slice().to_vec();
    replaced[1].center_half_size[0] = 3.0;
    let replaced = ResidentVisibilityInstances::new(replaced)?;
    let empty = ResidentVisibilityInstances::new(Vec::new())?;
    let lighting = lighting();
    let view = VisibilityView::with_eye(lighting.camera_matrix, lighting.eye)?;
    let mut ids = Vec::new();
    view.select(instances.as_slice(), &mut ids);
    assert_eq!(ids, [0]);

    for aa in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let (mut gpu, mut cpu) = indexed_targets(SIZE, aa)?;
        let gpu_draws = draws(|texture| gpu.upload_texture(texture))?;
        let cpu_draws = draws(|texture| cpu.upload_texture(texture))?;
        let input = indexed_frame(view, &mesh, &instances);
        assert_eq!(
            gpu.measure_visibility(input.visibility.unwrap(), 0, 1)?
                .visible_ids,
            ids
        );
        let make_frame = |uniforms, draws| Frame {
            draws,
            lighting: Some(LightingFrame {
                environment: None,
                radiance_3d: None,
                material_decals: None,
                vertices: &[],
                uniforms,
            }),
            ..input
        };
        let mut compare = |uniforms, instances, casters| -> Result<_> {
            let frame = |draws| Frame {
                visibility: Some(VisibilityFrame::with_mesh(view, &mesh, instances)),
                ..make_frame(uniforms, draws)
            };
            let image = gpu.draw_rgba8(frame(&gpu_draws))?;
            assert_eq!(cpu.draw_rgba8(frame(&cpu_draws))?, image);
            for (render, frame) in [
                (&gpu.render, frame(&gpu_draws)),
                (&cpu.render, frame(&cpu_draws)),
            ] {
                assert_eq!(
                    render.indexed_shadow_work(frame).unwrap().instances,
                    casters
                );
            }
            Ok(image)
        };
        let mut atlas_view = lighting;
        atlas_view.settings[2] = 1.;
        let atlas = compare(atlas_view, &instances, 4)?;
        for tile in [0, 48] {
            assert!(pixel(&atlas, tile + 22)[0] > 225);
            assert_eq!(pixel(&atlas, tile + 25), [137, 137, 137, 255]);
        }
        assert_eq!(compare(atlas_view, &expanded, 4)?, atlas);
        let mut shifted_far = atlas_view;
        shifted_far.shadow_cascades.far_matrix[3][0] = -10.;
        let shifted = compare(shifted_far, &expanded, 10)?;
        assert_eq!(pixel(&shifted, 22), pixel(&atlas, 22));
        assert!((185..=190).contains(&pixel(&shifted, 69)[0]));
        assert_eq!(compare(atlas_view, &expanded, 4)?, atlas);

        let mut local_view = lighting;
        local_view.settings[2] = 12.;
        let local = compare(local_view, &instances, 6)?;
        assert_eq!(pixel(&local, 42), [0, 0, 0, 255]);
        assert_eq!(pixel(&local, 53), [255, 255, 255, 255]);
        let unshadowed = compare(local_view, &receiver, 3)?;
        assert_eq!(pixel(&unshadowed, 42), [255, 255, 255, 255]);
        assert_eq!(compare(local_view, &expanded, 6)?, local);
        assert_eq!(compare(local_view, &replaced, 3)?, unshadowed);
        assert_eq!(compare(local_view, &expanded, 6)?, local);
        let original = compare(lighting, &instances, 6)?;

        let frame = make_frame(lighting, &gpu_draws);
        verify_viewport(&gpu, frame, &expanded, &empty, true)?;
        verify_viewport(&cpu, frame, &expanded, &empty, false)?;

        let total = gpu.timed_frame(frame)?;
        let times = gpu.last_lighting_timings().unwrap();
        assert!(times[..5].iter().all(|&time| time > 0.));
        assert_eq!(times[5], 0.0);
        assert!(total > times.into_iter().sum::<f64>());
        let total = cpu.timed_frame(make_frame(lighting, &cpu_draws))?;
        assert_eq!(cpu.last_lighting_timings().unwrap()[5], 0.0);
        assert_eq!(
            total,
            cpu.last_lighting_timings()
                .unwrap()
                .into_iter()
                .sum::<f64>()
        );
        let empty_frame = Frame {
            visibility: Some(VisibilityFrame::with_mesh(view, &mesh, &empty)),
            ..frame
        };
        let blank = gpu.draw_rgba8(empty_frame)?;
        assert!(gpu.last_lighting_timings().unwrap()[5] > 0.0);
        assert_eq!(
            blank,
            cpu.draw_rgba8(Frame {
                draws: &cpu_draws,
                ..empty_frame
            })?
        );
        assert_eq!(pixel(&blank, 42), [0, 0, 0, 255]);
        assert_ne!(blank, original);
        assert_eq!(gpu.draw_rgba8(frame)?, original);
        assert!(gpu.last_lighting_timings().unwrap()[5] > 0.0);
        println!(
            "{} {aa:?}, {ids:?} camera-visible, 6 caster instances across 3 of 10 tiles; excluded, moved tile, replaced and empty batches verified on indirect and direct paths",
            gpu.adapter_name()
        );
    }
    Ok(())
}

fn verify_viewport(
    offscreen: &WgpuOffscreen,
    frame: Frame<'_>,
    expanded: &ResidentVisibilityInstances,
    empty: &ResidentVisibilityInstances,
    gpu: bool,
) -> Result<()> {
    let render = &offscreen.render;
    let mut viewport = WgpuViewport::new_with_anti_aliasing(
        &render.adapter,
        &render.device,
        &render.queue,
        SIZE,
        offscreen.anti_aliasing(),
    )?;
    let viewport_draws = draws(|texture| viewport.upload_texture(texture))?;
    let batch = frame.visibility.unwrap();
    let viewport_frame = |instances| Frame {
        visibility: Some(VisibilityFrame::with_mesh(
            batch.view,
            batch.mesh().unwrap(),
            instances,
        )),
        draws: &viewport_draws,
        ..frame
    };
    crate::gpu_errors(&render.device, "validating indexed HDR viewport", || {
        let report = viewport.draw_with_diagnostics(viewport_frame(expanded), 1)?;
        let passes = [
            "Frustum cull",
            "Directional shadow",
            "Local shadow",
            "AO geometry",
            "HDR shade",
            "HDR bloom",
            "HDR resolve",
        ];
        assert_eq!(report.passes, &passes[usize::from(!gpu)..]);
        assert_eq!(report.visibility_candidates, Some(10));
        assert_eq!(report.indexed_shadow_instances, Some(6));
        assert_eq!(report.draw_calls, 12);
        assert_eq!(report.masked_draw_calls, 1);
        assert_eq!(report.gpu_visibility, gpu);
        assert_eq!(report.vertices, (!gpu).then_some(102));
        assert!(viewport.resize(Extent {
            width: 80,
            height: 48
        })?);
        let blank = viewport.draw_with_diagnostics(viewport_frame(empty), 2)?;
        assert_eq!(blank.indexed_shadow_instances, Some(0));
        assert_eq!(blank.draw_calls, if gpu { 6 } else { 2 });
        assert_eq!(blank.vertices, (!gpu).then_some(6));
        let after = viewport.draw_with_diagnostics(viewport_frame(expanded), 3)?;
        assert_eq!(after.passes, report.passes);
        assert_eq!(after.draw_calls, report.draw_calls);
        assert_eq!(
            after.indexed_shadow_instances,
            report.indexed_shadow_instances
        );
        Ok::<_, anyhow::Error>(())
    })??;
    Ok(())
}

fn pixel(bytes: &[u8], x: usize) -> [u8; 4] {
    bytes.as_chunks::<4>().0[24 * SIZE.width as usize + x]
}

fn mesh() -> Result<VisibilityMesh> {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for (left, right) in [(-1., -0.2), (0.2, 1.)] {
        let first = vertices.len() as u16;
        vertices.extend(
            [
                (left, -0.75, 0.),
                (right, -0.75, 1.),
                (right, 0.75, 1.),
                (left, 0.75, 0.),
            ]
            .map(|(x, y, u)| VisibilityMaterialVertex {
                position: [x, y, 0.],
                color: [1.; 4],
                uv: [u, 0.5],
                normal_roughness: [0., 0., 1., 1.5],
                tangent: [1., 0., 0., 1.],
                surface: [0., 0., 0.5, 1.],
                ..Default::default()
            }),
        );
        indices.extend([0, 1, 2, 0, 2, 3].map(|index| first + index));
    }
    VisibilityMesh::new_textured(vertices, indices)
}

fn draws(
    mut upload: impl FnMut(TextureUpload<'_>) -> Result<zeph_rhi::TextureHandle>,
) -> Result<[Draw; 2]> {
    let material = upload(TextureUpload {
        extent: Extent {
            width: 2,
            height: 1,
        },
        format: TextureFormat::Rgba8Unorm,
        mips: &[MATERIAL.to_vec()],
    })?;
    let sampler = TextureSampler {
        min_filter: TextureFilter::Nearest,
        mag_filter: TextureFilter::Nearest,
        ..Default::default()
    };
    Ok(std::array::from_fn(|range| Draw {
        first_vertex: (range * 6) as u32,
        vertex_count: 6,
        alpha: [AlphaMode::Opaque, AlphaMode::Mask][range],
        texture: Some(DrawTexture::DetailedMaterial {
            base_color: material,
            metallic_roughness: material,
            normal: material,
            occlusion: material,
            emissive: material,
            samplers: [sampler; 5],
            separate_uvs: true,
        }),
    }))
}

pub(super) fn lighting() -> LightingUniforms {
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let mut camera = identity;
    camera[2][0] = 10.;
    camera[3][0] = -2.5;
    let spot = LocalLightUniform {
        position_range: [8., 0., 1.25, 3.],
        color_intensity: [1.; 4],
        direction_inner_cos: [0., 0., -1., 0.95],
        cone: [0.75, 1., 1., 0.],
    };
    let point = LocalLightUniform {
        position_range: [0., 0., 1.25, 3.],
        color_intensity: [1.; 4],
        cone: [0., 0., 3., 0.],
        ..Default::default()
    };
    let mut uniforms = LightingUniforms {
        camera_matrix: camera,
        light_matrix: identity,
        eye: [0., 0., 1., 1.],
        sun: [0., 0., 1., 0.],
        settings: [0.; 4],
        local_light_count: [3, 0, 0, 0],
        bloom: [0., 0.4, 0., 0.],
        ao: AoUniform {
            settings: [1., 1., 0., 0.],
        },
        view_depth: [0., 0., -1., 8.],
        shadow_cascades: ShadowCascadeUniform {
            far_matrix: identity,
            depth: [3., 4., 9., 10.],
            bias: [0.001, 0.001, 0., 0.],
        },
        ..LightingUniforms::zeroed()
    };
    uniforms.local_lights[0] = spot;
    uniforms.local_lights[1] = LocalLightUniform {
        cone: [0.75, 1., 2., 0.],
        ..spot
    };
    uniforms.local_lights[2] = point;
    uniforms.local_shadows.counts[0] = 8;
    let mut outside = identity;
    outside[3][0] = 8.;
    uniforms.local_shadows.matrices.fill(outside);
    let (near, far, light_z) = (0.03, 3., 1.25);
    uniforms.local_shadows.matrices[7] = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., near / (far - near), -1.],
        [0., 0., near * (far - light_z) / (far - near), light_z],
    ];
    uniforms
}
