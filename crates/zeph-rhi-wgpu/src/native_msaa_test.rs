use anyhow::Result;
use zeph_rhi::{
    AntiAliasing, Draw, DrawTexture, Extent, Frame, LightingFrame, LightingUniforms,
    LightingVertex, Options, TextureFormat, TextureUpload, Vertex, VisibilityFrame,
    VisibilityInstance, VisibilityView,
};

use crate::{WgpuOffscreen, attachments};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_msaa_resolves_coverage_and_preserves_scene_passes() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let extent = Extent {
        width: 32,
        height: 32,
    };
    let mut single = WgpuOffscreen::new(extent, true)?;
    let mut multisample = WgpuOffscreen::new_with_options(
        extent,
        Options {
            validation: true,
            anti_aliasing: AntiAliasing::Msaa4x,
            ..Default::default()
        },
    )?;
    assert_eq!(single.anti_aliasing(), AntiAliasing::Off);
    assert_eq!(
        attachments::negotiate(
            AntiAliasing::Msaa4x,
            &multisample.render.adapter,
            &multisample.render.device,
            wgpu::TextureFormat::Bc1RgbaUnorm,
        ),
        AntiAliasing::Off
    );
    let positions = [[-1.0, -1.0, 0.5], [1.0, -1.0, 0.5], [-1.0, 1.0, 0.5]];
    let vertices = positions.map(|[x, y, z]| Vertex {
        clip_position: [x, y, z, 1.0],
        color: [1.0; 4],
        ..Default::default()
    });
    let draws = [Draw {
        first_vertex: 0,
        vertex_count: 3,
        alpha: zeph_rhi::AlphaMode::Opaque,
        texture: None,
    }];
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
    let base = Frame {
        vertices: &vertices,
        draws: &draws,
        ..empty
    };
    let reference = single.draw_rgba8(base)?;
    let resolved = multisample.draw_rgba8(base)?;
    println!(
        "{} effective {}",
        multisample.adapter_name(),
        multisample.anti_aliasing().as_str()
    );
    if multisample.anti_aliasing() == AntiAliasing::Off {
        assert_eq!(resolved, reference);
        return Ok(());
    }

    let samples = |value| matches!(value, 136..=137 | 187..=188 | 224..=225);
    assert!(
        reference
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| matches!(pixel[0], 0 | 255))
    );
    let mut edges = std::collections::BTreeSet::new();
    for &[r, g, b, a] in resolved.as_chunks::<4>().0 {
        assert_eq!([g, b, a], [r, r, 255]);
        if r != 0 && r != 255 {
            assert!(samples(r), "unexpected encoded LDR coverage value {r}");
            edges.insert(r);
        }
    }
    assert!(!edges.is_empty(), "the diagonal had no partial coverage");
    println!("sRGB diagonal edge values {edges:?}");

    let texture = multisample.upload_texture(TextureUpload {
        extent: Extent {
            width: 1,
            height: 1,
        },
        format: TextureFormat::Rgba8Srgb,
        mips: &[vec![255; 4]],
    })?;
    let textured = [Draw {
        texture: Some(DrawTexture::Sprite(texture)),
        ..draws[0]
    }];
    assert_eq!(
        multisample.draw_rgba8(Frame {
            draws: &textured,
            ..base
        })?,
        resolved
    );

    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let geometry = positions.map(|position| LightingVertex {
        position,
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [1.0, 1.0, 1.0, 0.0],
        roughness: 0.5,
        emission: 0.0,
    });
    let hdr = multisample.draw_rgba8(Frame {
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            vertices: &geometry,
            uniforms: LightingUniforms {
                camera_matrix: identity,
                light_matrix: identity,
                eye: [0.0, 0.0, 1.0, 1.0],
                sun: [0.0, 0.0, 1.0, 1.0],
                settings: [0.0, 0.0, 2.0, 0.0],
                local_light_count: [0; 4],
                local_lights: Default::default(),
                fog: Default::default(),
                bloom: [0.0; 4],
                grade: Default::default(),
                ao: Default::default(),
                view_depth: [0.0; 4],
                height_fog: Default::default(),
                shadow_cascades: Default::default(),
                local_shadows: Default::default(),
                sky_matrix: Default::default(),
                environment_irradiance: Default::default(),
                grade_ranges: Default::default(),
                screen_edges: Default::default(),
            },
        }),
        ..empty
    })?;
    for (&[coverage, ..], &[r, g, b, a]) in resolved
        .as_chunks::<4>()
        .0
        .iter()
        .zip(hdr.as_chunks::<4>().0)
    {
        assert_eq!([r, b, a], [g, coverage, 255]);
        if samples(coverage) {
            assert!(
                r < b,
                "normal color was not resolved with the uncovered samples"
            );
        }
    }

    let gpu_visibility = multisample.render.visibility_capacity() > 0;
    let instances = [VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.5, 0.28],
        color: [0.0, 1.0, 0.0, 1.0],
    }];
    let visible = multisample.draw_rgba8(Frame {
        visibility: Some(VisibilityFrame::new(
            VisibilityView::new(identity)?,
            &instances,
        )),
        ..empty
    })?;
    assert!(visible.as_chunks::<4>().0.iter().any(|pixel| pixel[1] > 0));
    assert_eq!(multisample.draw_rgba8(base)?, resolved);
    println!("visibility GPU path {gpu_visibility}");
    Ok(())
}
