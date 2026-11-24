use zeph_rhi::IndexedTransparency;

use super::*;

#[test]
#[ignore = "requires a native wgpu GPU with indirect draw and compute timestamps"]
fn native_weighted_indexed_blends_resolve_crossing_and_preserve_depth() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let instances = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0., 0., 0.2, 1.],
        color: [1., 1., 1., 0.8],
    }])?;
    let empty = ResidentVisibilityInstances::new(Vec::new())?;
    let mut unaliased = Vec::new();
    for aa in [AntiAliasing::Off, AntiAliasing::Msaa4x, AntiAliasing::Fxaa] {
        let (mut gpu, mut cpu) = indexed_targets(SIZE, aa)?;
        let gpu_draws = draws(|texture| gpu.upload_texture(texture))?;
        let cpu_draws = draws(|texture| cpu.upload_texture(texture))?;
        let reversed_draws = permuted_draws(gpu_draws);
        for (case, (hdr, ao)) in [(false, false), (true, false), (true, true)]
            .into_iter()
            .enumerate()
        {
            let (mesh, reversed) = crossing_mesh(if hdr { 4. } else { 1. })?;
            let frame = weighted_frame(&mesh, &instances, &gpu_draws, hdr, ao)?;
            let image = gpu.draw_rgba8(frame)?;
            let work = gpu.render.indexed_blend_work(frame).unwrap();
            let samples = crate::attachments::sample_count(aa);
            assert_eq!(work.transparency, Some(IndexedTransparency::Weighted));
            assert_eq!((work.runs, work.instances), (2, 2));
            assert_eq!(
                work.weighted_attachment_bytes,
                attachment_bytes(SIZE, hdr, samples)
            );
            let reversed = weighted_frame(&reversed, &instances, &reversed_draws, hdr, ao)?;
            assert_eq!(gpu.draw_rgba8(reversed)?, image);
            assert_eq!(
                cpu.draw_rgba8(Frame {
                    draws: &cpu_draws,
                    ..frame
                })?,
                image
            );

            let clear_green = [0, encode(if hdr { 4. } else { 1. }, hdr), 0, 255];
            assert_pixel(pixel(&image, 25), clear_green);
            assert_pixel(pixel(&image, 78), clear_green);
            for x in [34, 48, 61, 66] {
                assert_pixel(pixel(&image, x), expected_crossing(x, hdr));
            }
            assert!(pixel(&image, 34)[0] < pixel(&image, 34)[2]);
            assert!(pixel(&image, 61)[0] > pixel(&image, 61)[2]);
            if aa == AntiAliasing::Off {
                unaliased.push(pixel(&image, 18));
            } else if aa == AntiAliasing::Msaa4x {
                let edge = pixel(&image, 18);
                assert_ne!(edge, unaliased[case], "4× opaque edge coverage");
                assert!(edge[1] > 0 && edge[1] < clear_green[1]);
            }

            let no_transparency = weighted_frame(&mesh, &empty, &gpu_draws, hdr, ao)?;
            let blank = gpu.draw_rgba8(no_transparency)?;
            assert!(blank.as_chunks::<4>().0.iter().all(|pixel| *pixel == BLACK));
            let work = gpu.render.indexed_blend_work(no_transparency).unwrap();
            assert_eq!(
                (work.runs, work.instances, work.weighted_attachment_bytes),
                (0, 0, 0)
            );
            assert_eq!(gpu.draw_rgba8(frame)?, image);
            assert!(gpu.timed_frame(frame)?.is_finite());
            println!(
                "{} {aa:?}, HDR {hdr}, AO {ao}: left {:?}, right {:?}, opaque edge {:?}",
                gpu.adapter_name(),
                pixel(&image, 34),
                pixel(&image, 61),
                pixel(&image, 18)
            );
        }

        let (mesh, _) = crossing_mesh(1.)?;
        verify_weighted_viewport(&gpu, &mesh, &instances, &empty)?;
        let weighted = weighted_frame(&mesh, &instances, &gpu_draws, false, false)?;
        let sorted = Frame {
            visibility: weighted
                .visibility
                .map(|batch| batch.with_transparency(IndexedTransparency::Sorted)),
            ..weighted
        };
        let baseline = gpu.draw_rgba8(sorted)?;
        assert_ne!(gpu.draw_rgba8(weighted)?, baseline);
        gpu.render.disable_weighted_transparency();
        assert_eq!(gpu.draw_rgba8(weighted)?, baseline);
        let work = gpu.render.indexed_blend_work(weighted).unwrap();
        assert_eq!(work.transparency, Some(IndexedTransparency::Sorted));
        assert_eq!(work.weighted_attachment_bytes, 0);
        assert_eq!(gpu.anti_aliasing(), aa);
    }
    Ok(())
}

fn verify_weighted_viewport(
    target: &WgpuOffscreen,
    mesh: &VisibilityMesh,
    instances: &ResidentVisibilityInstances,
    empty: &ResidentVisibilityInstances,
) -> Result<()> {
    let render = &target.render;
    let aa = target.anti_aliasing();
    let samples = crate::attachments::sample_count(aa);
    let mut viewport = WgpuViewport::new_with_anti_aliasing(
        &render.adapter,
        &render.device,
        &render.queue,
        SIZE,
        aa,
    )?;
    let draws = draws(|texture| viewport.upload_texture(texture))?;
    let resized = Extent {
        width: 98,
        height: 46,
    };
    crate::gpu_errors(
        &render.device,
        "validating weighted transparency viewport",
        || {
            let standard = weighted_frame(mesh, instances, &draws, false, false)?;
            let hdr = weighted_frame(mesh, instances, &draws, true, true)?;
            let blank = weighted_frame(mesh, empty, &draws, true, true)?;
            let report = viewport.draw_with_diagnostics(standard, 1)?;
            assert_eq!(report.passes.contains(&"FXAA"), aa == AntiAliasing::Fxaa);
            assert_eq!(
                report.indexed_transparency,
                Some(IndexedTransparency::Weighted)
            );
            assert_eq!(
                report.weighted_attachment_bytes,
                attachment_bytes(SIZE, false, samples)
            );
            assert_eq!(
                (report.blended_draw_calls, report.indexed_blend_instances),
                (2, Some(2))
            );
            assert!(viewport.resize(resized)?);
            let report = viewport.draw_with_diagnostics(hdr, 2)?;
            assert_eq!(
                report.weighted_attachment_bytes,
                attachment_bytes(resized, true, samples)
            );
            assert_eq!(
                viewport
                    .draw_with_diagnostics(blank, 3)?
                    .weighted_attachment_bytes,
                0
            );
            assert_eq!(
                viewport
                    .draw_with_diagnostics(hdr, 4)?
                    .weighted_attachment_bytes,
                report.weighted_attachment_bytes
            );
            for samples in 1..=2 {
                let temporal = viewport
                    .draw_temporal(hdr, &[], true, Some(5))?
                    .expect("weighted HDR with temporal AA");
                assert_eq!(temporal.samples, samples);
                let report = temporal.diagnostics.unwrap();
                assert_eq!(
                    report.indexed_transparency,
                    Some(IndexedTransparency::Weighted)
                );
                assert_eq!(
                    report.weighted_attachment_bytes,
                    attachment_bytes(resized, true, 1)
                );
                assert!(report.passes.contains(&zeph_rhi::HDR_TEMPORAL_COMPOSE_PASS));
                assert!(report.gpu_visibility && report.ao_active);
            }
            assert_eq!(
                viewport
                    .draw_with_diagnostics(hdr, 6)?
                    .weighted_attachment_bytes,
                report.weighted_attachment_bytes
            );
            Ok::<_, anyhow::Error>(())
        },
    )??;
    Ok(())
}

fn attachment_bytes(extent: Extent, hdr: bool, samples: u32) -> u64 {
    u64::from(extent.width * extent.height * samples * if hdr { 18 } else { 14 })
}

fn weighted_frame<'a>(
    mesh: &'a VisibilityMesh,
    instances: &'a ResidentVisibilityInstances,
    draws: &'a [Draw],
    hdr: bool,
    ao: bool,
) -> Result<Frame<'a>> {
    let base = make_frame(mesh, instances, 1., hdr, ao)?;
    Ok(Frame {
        draws,
        visibility: base
            .visibility
            .map(|batch| batch.with_transparency(IndexedTransparency::Weighted)),
        ..base
    })
}

fn crossing_mesh(emission: f32) -> Result<(VisibilityMesh, VisibilityMesh)> {
    let mesh = mesh(true, emission)?;
    let mut vertices = mesh.material_vertices().unwrap().to_vec();
    for (index, vertex) in vertices[..8].iter_mut().enumerate() {
        let slope = if index < 4 { 0.18 } else { -0.18 };
        vertex.position[2] = 0.14 + slope * vertex.position[0];
    }
    let mut reversed = mesh.indices().to_vec();
    reversed[..12].rotate_left(6);
    Ok((
        VisibilityMesh::new_textured(vertices.clone(), mesh.indices().to_vec())?,
        VisibilityMesh::new_textured(vertices, reversed)?,
    ))
}

fn permuted_draws(mut materials: [Draw; 4]) -> [Draw; 4] {
    materials.swap(0, 1);
    materials[0].first_vertex = 0;
    materials[1].first_vertex = 6;
    materials
}

fn expected_crossing(pixel_x: usize, hdr: bool) -> [u8; 4] {
    let x = 2. * (pixel_x as f32 + 0.5) / SIZE.width as f32 - 1.;
    let weight = |z: f32| 0.0625 + (1. - 0.0625) * z.powi(2);
    let red = weight(0.34 + 0.18 * x);
    let blue = weight(0.34 - 0.18 * x);
    let alpha = 0.5 * 0.8 * 128. / 255.;
    let multiplier = (1. - (1.0_f32 - alpha).powi(2)) * if hdr { 4. } else { 1. };
    [
        encode(multiplier * red / (red + blue), hdr),
        0,
        encode(multiplier * blue / (red + blue), hdr),
        255,
    ]
}
