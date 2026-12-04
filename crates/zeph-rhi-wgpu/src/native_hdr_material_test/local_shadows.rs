use bytemuck::Zeroable;
use zeph_rhi::{
    LocalLightUniform, LocalShadowUniform, LocalShadowUpdate, ResidentVisibilityInstances,
    ShadowCascadeUniform, VisibilityFrame, VisibilityInstance, VisibilityMaterialVertex,
    VisibilityMesh, VisibilityView,
};

use super::{
    AlphaMode, AntiAliasing, AoUniform, Extent, Frame, LightingFrame, LightingUniforms,
    LightingVertex, MaterialDetailVertex, MaterialUvVertex, Options, Result, SIZE, TextureFormat,
    TextureUpload, Vertex, WgpuOffscreen, material_draw, pixel, quad, upload,
};
use crate::{WgpuViewport, gpu_errors};

const CUTOUT: [[u8; 4]; 2] = [[0, 0, 0, 255], [0, 0, 0, 0]];
const OPAQUE: [[u8; 4]; 1] = [[0, 0, 0, 255]];

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_local_shadow_tiles_preserve_cutouts_timings_and_resize() -> Result<()> {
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
        check_shadows(&mut target)?;
        if anti_aliasing == AntiAliasing::Off {
            check_moving_indexed_cutout(&mut target)?;
        }
    }
    Ok(())
}

fn check_moving_indexed_cutout(target: &mut WgpuOffscreen) -> Result<()> {
    let cutout = upload(target, &CUTOUT)?;
    let white = upload(target, &[[255; 4]])?;
    let vertices = [[-1.0, 1.0], [-1.0, 1.0]]
        .into_iter()
        .flat_map(|x| {
            quad(x, 0.0).map(|[x, y, z, u]| VisibilityMaterialVertex {
                position: [x, y, z],
                uv: [u, 0.5],
                normal_roughness: [0.0, 0.0, 1.0, 1.5],
                color: [1.0; 4],
                emissive_occlusion: [0.0, 0.0, 0.0, 1.0],
                surface: [0.0, 1.0, 0.5, 2.0],
                ..Default::default()
            })
        })
        .collect();
    let mesh = VisibilityMesh::new_authored(vertices, (0..12).collect(), vec![vec![6], vec![6]])?;
    let draws = [
        material_draw(0, AlphaMode::Opaque, white, white, white),
        material_draw(6, AlphaMode::Mask, cutout, white, white),
    ];
    let pose = |x, z, half| VisibilityInstance {
        center_half_size: [x, 0.0, z, half],
        color: [1.0; 4],
    };
    let receiver = pose(0.0, 0.25, 0.8);
    let original = pose(0.0, 0.95, 0.55);
    let displaced = pose(0.4, 0.95, 0.55);
    let initial = ResidentVisibilityInstances::new_moving_authored_groups(vec![
        vec![receiver],
        vec![original],
    ])?;
    let moved = initial.with_moved_instances(vec![receiver, displaced])?;
    let reference =
        ResidentVisibilityInstances::new_authored_groups(vec![vec![receiver], vec![displaced]])?;
    let light = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let mut camera = light;
    camera[2][0] = 20.0;
    camera[3][0] = -5.0;
    let uniforms = LightingUniforms {
        camera_matrix: camera,
        light_matrix: light,
        eye: [0.0, 0.0, 1.0, 1.0],
        sun: [0.0, 0.0, 1.0, 3.0],
        settings: [0.0, 0.0, 11.0, 0.0],
        view_depth: [0.0, 0.0, -1.0, 8.0],
        ..LightingUniforms::zeroed()
    };
    let view = VisibilityView::with_eye(camera, uniforms.eye)?;
    assert!(!view.contains(&original) && !view.contains(&displaced));
    let frame = |batch| Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &draws,
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            vertices: &[],
            uniforms,
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(VisibilityFrame::with_mesh(view, &mesh, batch)),
    };
    let before = target.draw_rgba8(frame(&initial))?;
    let after = target.draw_rgba8(frame(&moved))?;
    let left = SIZE.width as usize * 7 / 20;
    let right = SIZE.width as usize * 5 / 8;
    let before_samples = [pixel(&before, left), pixel(&before, right)];
    let after_samples = [pixel(&after, left), pixel(&after, right)];
    assert!(
        before_samples[1][0].saturating_sub(before_samples[0][0]) > 25,
        "{before_samples:?}"
    );
    assert_eq!(after_samples, [before_samples[1], before_samples[0]]);
    assert_eq!(after, target.draw_rgba8(frame(&moved))?);
    assert_eq!(after, target.draw_rgba8(frame(&reference))?);
    println!(
        "{}: off-camera mask shadow follows the wide-index caster snapshot",
        target.adapter_name()
    );

    let static_mask = pose(-0.49, 0.95, 0.25);
    let groups = |moving| vec![vec![receiver], vec![moving, static_mask]];
    let initial =
        ResidentVisibilityInstances::new_partitioned_authored_groups(groups(original), [1])?;
    let moved = initial.with_moved_instances(vec![receiver, displaced, static_mask])?;
    let full_initial = ResidentVisibilityInstances::new_authored_groups(groups(original))?;
    let full_moved = ResidentVisibilityInstances::new_authored_groups(groups(displaced))?;
    let mut local = uniforms;
    local.settings[2] = 12.0;
    local.local_light_count[0] = 1;
    local.local_lights[0] = LocalLightUniform {
        position_range: [0.0, 0.0, 1.25, 3.0],
        color_intensity: [1.0; 4],
        direction_inner_cos: [0.0, 0.0, -1.0, 0.95],
        cone: [0.5, 1.0, 1.0, 0.0],
    };
    local.local_shadows.counts[0] = 1;
    local.local_shadows.matrices[0] = light;
    let local_frame = |batch| Frame {
        lighting: Some(LightingFrame {
            uniforms: local,
            ..frame(batch).lighting.unwrap()
        }),
        ..frame(batch)
    };

    let expected_initial = target.draw_rgba8(local_frame(&full_initial))?;
    let expected_moved = target.draw_rgba8(local_frame(&full_moved))?;
    assert_ne!(expected_initial, expected_moved);
    assert_eq!(
        pixel(&expected_moved, SIZE.width as usize / 5),
        [0, 0, 0, 255]
    );
    let seed_frame = local_frame(&initial);
    let restore_frame = local_frame(&moved);
    assert_eq!(target.draw_rgba8(seed_frame)?, expected_initial);
    assert!(target.last_lighting_timings().unwrap()[5] > 0.0);
    let seed_work = target.render.indexed_shadow_work(seed_frame).unwrap();
    assert_eq!(target.draw_rgba8(restore_frame)?, expected_moved);
    assert!(target.last_lighting_timings().unwrap()[5] > 0.0);
    let restore_work = target.render.indexed_shadow_work(restore_frame).unwrap();
    let render = &target.render;
    let depth_copy = crate::lighting::supports_local_depth_copy(&render.adapter, &render.device)
        && render
            .device
            .features()
            .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
    assert_eq!(
        seed_work.instances - restore_work.instances,
        if depth_copy { 2 } else { 0 }
    );

    assert_eq!(target.draw_rgba8(restore_frame)?, expected_moved);
    assert_eq!(target.last_lighting_timings().unwrap()[5], 0.0);
    let reused_work = target.render.indexed_shadow_work(restore_frame).unwrap();
    assert_eq!(
        restore_work.instances - reused_work.instances,
        if depth_copy { 1 } else { 3 }
    );
    let mut inactive = restore_frame;
    inactive.lighting.as_mut().unwrap().uniforms.settings[2] = 11.0;
    target.draw_rgba8(inactive)?;
    assert_eq!(target.last_lighting_timings().unwrap()[5], 0.0);
    assert_eq!(target.draw_rgba8(restore_frame)?, expected_moved);
    assert!(target.last_lighting_timings().unwrap()[5] > 0.0);
    assert_eq!(
        target
            .render
            .indexed_shadow_work(restore_frame)
            .unwrap()
            .instances,
        seed_work.instances
    );
    let flat = quad([0.62, 0.80], 0.95).map(|[x, y, z, _]| LightingVertex {
        position: [x, y, z],
        normal: [0.0, 0.0, 1.0],
        roughness: 0.5,
        ..Default::default()
    });
    let sculpted = flat.map(|mut vertex| {
        vertex.position[0] -= 0.45;
        vertex
    });
    let mixed_initial = initial.with_motion_partition(0..initial.len())?;
    let mixed_moved = mixed_initial.with_moved_instances(moved.as_slice().to_vec())?;
    let mixed_frame = |batch, vertices| Frame {
        lighting: Some(LightingFrame {
            vertices,
            ..local_frame(batch).lighting.unwrap()
        }),
        ..local_frame(batch)
    };
    let reference_initial = target.draw_rgba8(mixed_frame(&full_initial, &flat))?;
    let reference_moved = target.draw_rgba8(mixed_frame(&full_moved, &flat))?;
    let reference_sculpted = target.draw_rgba8(mixed_frame(&full_moved, &sculpted))?;
    assert_ne!(
        reference_initial, expected_initial,
        "flat casts a visible shadow"
    );
    assert_ne!(reference_initial, reference_moved);
    assert_ne!(reference_moved, reference_sculpted);
    for (batch, vertices, image, update) in [
        (
            &mixed_initial,
            &flat,
            &reference_initial,
            LocalShadowUpdate::Redraw,
        ),
        (
            &mixed_moved,
            &flat,
            &reference_moved,
            LocalShadowUpdate::Redraw,
        ),
        (
            &mixed_moved,
            &flat,
            &reference_moved,
            LocalShadowUpdate::Reuse,
        ),
        (
            &mixed_moved,
            &sculpted,
            &reference_sculpted,
            LocalShadowUpdate::Redraw,
        ),
        (
            &mixed_moved,
            &sculpted,
            &reference_sculpted,
            LocalShadowUpdate::Reuse,
        ),
    ] {
        assert_eq!(
            target.draw_rgba8(mixed_frame(batch, vertices))?,
            *image,
            "{update:?}"
        );
        assert_eq!(target.render.local_shadow_update(), update);
        let ns = target.last_lighting_timings().unwrap()[5];
        assert_eq!(ns == 0.0, update == LocalShadowUpdate::Reuse);
    }
    println!(
        "{}: mixed local atlas reused until caster or terrain edits",
        target.adapter_name()
    );
    Ok(())
}

fn check_shadows(target: &mut WgpuOffscreen) -> Result<()> {
    let cutout = upload(target, &CUTOUT)?;
    let opaque = upload(target, &OPAQUE)?;
    let receiver = quad([-0.8, 0.8], 0.25).map(|[x, y, z, _]| LightingVertex {
        position: [x, y, z],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.8, 0.8, 0.8, 0.0],
        roughness: 0.5,
        emission: 0.0,
    });
    let material = |z, alpha: AlphaMode| {
        quad([-0.55, 0.55], z).map(|[x, y, z, u]| Vertex {
            clip_position: [x, y, z, 1.0],
            color: [0.0, 0.0, 0.0, 1.0],
            uv: [u, 0.5],
            normal_roughness: [0.0, 0.0, 1.0, 1.5],
            view_metallic: [1.0, alpha.lighting_code(), 0.0, 0.0],
        })
    };
    let vertices = [
        material(0.75, AlphaMode::Mask),
        material(0.75, AlphaMode::Blend),
    ];
    let draws = [
        material_draw(0, AlphaMode::Mask, cutout, opaque, opaque),
        material_draw(6, AlphaMode::Blend, opaque, opaque, opaque),
    ];
    let details = [MaterialDetailVertex {
        emissive_occlusion: [1.0; 4],
        alpha_cutoff: 0.5,
        ..Default::default()
    }; 12];
    let uvs = [MaterialUvVertex::default(); 12];
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let mut camera = identity;
    // Keep the receiver fixed and move the higher casters beyond the camera's right edge.
    camera[2][0] = 6.0;
    camera[3][0] = -1.5;
    let point = LocalLightUniform {
        position_range: [0.0, 0.0, 1.25, 3.0],
        color_intensity: [1.0, 0.0, 0.0, 2.0],
        ..Default::default()
    };
    let spot = LocalLightUniform {
        direction_inner_cos: [0.0, 0.0, -1.0, 0.95],
        cone: [0.75, 1.0, 1.0, 0.0],
        ..point
    };
    let mut uniforms = LightingUniforms {
        camera_matrix: camera,
        light_matrix: identity,
        eye: [0.0, 0.0, 1.0, 1.0],
        sun: [0.0, 0.0, 1.0, 0.0],
        settings: [0.0, 0.0, 5.0, 0.0],
        local_light_count: [1, 0, 0, 0],
        view_depth: [0.0, 0.0, -1.0, 8.0],
        ..LightingUniforms::zeroed()
    };
    uniforms.local_lights[0] = point;
    let frame = |uniforms| Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: vertices.as_flattened(),
        material_details: &details,
        material_uvs: &uvs,
        draws: &draws,
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            vertices: &receiver,
            uniforms,
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let unshadowed = target.draw_rgba8(frame(uniforms))?;
    let left = 32;
    let right = 63;
    assert!(pixel(&unshadowed, left)[0] > 100);
    assert!(pixel(&unshadowed, right)[0] > 100);

    let far = point.position_range[3];
    let near = far * 0.01;
    let light_z = point.position_range[2];
    let matrix = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, near / (far - near), -1.0],
        [0.0, 0.0, near * (far - light_z) / (far - near), light_z],
    ];
    let mut local = uniforms;
    local.local_light_count[0] = 3;
    local.local_lights[..2].fill(LocalLightUniform {
        position_range: [8.0, 0.0, light_z, far],
        ..spot
    });
    local.local_lights[1].cone[2] = 2.0;
    local.local_lights[2] = point;
    local.local_lights[2].cone[2] = 3.0;
    local.local_shadows.counts[0] = 8;
    let mut outside = identity;
    outside[3][0] = 8.0;
    local.local_shadows.matrices.fill(outside);
    local.local_shadows.matrices[7] = matrix;

    let check_cutout = |target: &mut WgpuOffscreen, uniforms| -> Result<()> {
        let image = target.draw_rgba8(frame(uniforms))?;
        let shadowed = pixel(&image, left);
        let open = pixel(&image, right);
        assert_eq!(shadowed, [0, 0, 0, 255]);
        assert!(
            open[0] > 100,
            "cutout and blended layers must transmit {open:?}"
        );
        assert!(target.last_lighting_timings().unwrap()[5] > 0.0);
        println!(
            "{} {} faces {} shadowed {shadowed:?}, open {open:?}",
            target.adapter_name(),
            target.anti_aliasing().as_str(),
            frame(uniforms).lighting.unwrap().local_shadow_face_count()
        );
        Ok(())
    };
    check_cutout(target, local)?;
    let flat_caster = receiver.map(|mut vertex| {
        vertex.position[2] = 0.75;
        vertex
    });
    let with_caster = [receiver, flat_caster];
    let mut caster_frame = frame(local);
    caster_frame.lighting.as_mut().unwrap().vertices = with_caster.as_flattened();
    assert_eq!(
        pixel(&target.draw_rgba8(caster_frame)?, right),
        [0, 0, 0, 255]
    );
    check_cutout(target, local)?;
    let mut reversed = vertices;
    for triangle in reversed[0].as_chunks_mut::<3>().0 {
        triangle.swap(1, 2);
    }
    assert_eq!(
        target.draw_rgba8(Frame {
            vertices: reversed.as_flattened(),
            ..frame(local)
        })?,
        unshadowed
    );
    let mut spot_only = uniforms;
    spot_only.local_lights[0] = spot;
    spot_only.local_shadows.counts[0] = 1;
    spot_only.local_shadows.matrices[0] = matrix;
    check_cutout(target, spot_only)?;
    assert_eq!(target.draw_rgba8(frame(uniforms))?, unshadowed);
    assert_eq!(target.last_lighting_timings().unwrap()[5], 0.0);

    let cascades = ShadowCascadeUniform {
        far_matrix: identity,
        depth: [3.0, 4.0, 9.0, 10.0],
        bias: [0.001, 0.001, 0.0, 0.0],
    };
    for (bloom, ao) in [(true, false), (false, true), (true, true), (false, false)] {
        for enabled in [true, false] {
            let mut active = if enabled { local } else { uniforms };
            active.settings[2] = 0.0;
            active.bloom[1] = f32::from(bloom);
            active.ao = AoUniform {
                settings: [1.0, f32::from(ao), 0.0, 0.0],
            };
            active.shadow_cascades = cascades;
            let total = target.timed_frame(frame(active))?;
            let times = target.last_lighting_timings().unwrap();
            assert_eq!(times[3] > 0.0, bloom, "{times:?}");
            assert_eq!(times[4] > 0.0, ao, "{times:?}");
            assert_eq!(times[5] > 0.0, enabled, "{times:?}");
            assert_eq!(total, times.into_iter().sum::<f64>());
        }
    }
    let mut diagnostic = local;
    diagnostic.settings[2] = 12.0;
    let visibility = target.draw_rgba8(frame(diagnostic))?;
    assert_eq!(pixel(&visibility, left), [0, 0, 0, 255]);
    assert_eq!(pixel(&visibility, right), [255, 255, 255, 255]);
    diagnostic.settings[2] = 1.0;
    assert_eq!(
        target.timed_frame(frame(diagnostic))?,
        target
            .last_lighting_timings()
            .unwrap()
            .into_iter()
            .sum::<f64>()
    );
    assert_eq!(target.last_lighting_timings().unwrap()[5], 0.0);

    check_viewport(target, frame(local), frame(uniforms))?;
    local.local_shadows = LocalShadowUniform::default();
    assert!(
        target
            .timed_frame(frame(local))
            .unwrap_err()
            .to_string()
            .contains("invalid local shadow face")
    );
    assert!(target.last_lighting_timings().is_none());
    Ok(())
}

fn check_viewport(target: &WgpuOffscreen, active: Frame<'_>, inactive: Frame<'_>) -> Result<()> {
    let render = &target.render;
    let mut viewport = WgpuViewport::new_with_anti_aliasing(
        &render.adapter,
        &render.device,
        &render.queue,
        SIZE,
        target.anti_aliasing(),
    )?;
    let mut upload = |texels: &[[u8; 4]]| {
        viewport.upload_texture(TextureUpload {
            extent: Extent {
                width: texels.len() as u32,
                height: 1,
            },
            format: TextureFormat::Rgba8Unorm,
            mips: &[texels.as_flattened().to_vec()],
        })
    };
    let cutout = upload(&CUTOUT)?;
    let opaque = upload(&OPAQUE)?;
    let draws = [
        material_draw(0, AlphaMode::Mask, cutout, opaque, opaque),
        material_draw(6, AlphaMode::Blend, opaque, opaque, opaque),
    ];
    let active = Frame {
        draws: &draws,
        ..active
    };
    let inactive = Frame {
        draws: &draws,
        ..inactive
    };
    let reports = gpu_errors(&render.device, "validating local shadow viewport", || {
        let before = viewport.draw_with_diagnostics(active, 1)?;
        assert!(viewport.resize(Extent {
            width: 81,
            height: 43,
        })?);
        let inactive = viewport.draw_with_diagnostics(inactive, 2)?;
        let resized = viewport.draw_with_diagnostics(active, 3)?;
        Ok::<_, anyhow::Error>([before, inactive, resized])
    })??;
    let [before, inactive, resized] = reports;
    assert_eq!(before.local_shadow_faces, 8);
    assert_eq!(before.draw_calls - inactive.draw_calls, 16);
    assert_eq!(before.vertices.unwrap() - inactive.vertices.unwrap(), 96);
    assert_eq!(
        before.passes,
        [
            "Directional shadow",
            "Local shadow",
            "HDR shade",
            "HDR resolve"
        ]
    );
    assert_eq!(resized.passes, before.passes);
    assert_eq!(resized.local_shadow_faces, before.local_shadow_faces);
    assert_eq!(resized.draw_calls, before.draw_calls);
    assert_eq!(resized.vertices, before.vertices);
    assert_eq!(inactive.local_shadow_faces, 0);
    Ok(())
}
