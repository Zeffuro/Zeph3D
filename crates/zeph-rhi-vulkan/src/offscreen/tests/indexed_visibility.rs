use zeph_rhi::{
    MAX_RESIDENT_VISIBILITY_INSTANCES, ResidentVisibilityInstances, TextureAddressMode,
    VisibilityFrame, VisibilityInstance, VisibilityMaterialVertex, VisibilityMesh, VisibilityView,
};

use super::*;

#[test]
#[ignore = "requires native Vulkan with timestamps, 4x MSAA and the validation layer on Windows"]
fn native_indexed_visibility_reuses_mesh_and_resets_empty_batches() -> Result<()> {
    let extent = Extent {
        width: 32,
        height: 32,
    };
    let positions = vec![
        [-1.0, -1.0, 0.0, 1.0],
        [1.0, -1.0, 0.0, 1.0],
        [1.0, 1.0, 0.0, 1.0],
        [-1.0, 1.0, 0.0, 1.0],
    ];
    let mesh = VisibilityMesh::new(positions.clone(), vec![0, 1, 3])?;
    let replacement = VisibilityMesh::new(positions, vec![1, 2, 3])?;
    let instance = |center_half_size, color| VisibilityInstance {
        center_half_size,
        color,
    };
    let mut candidates =
        vec![instance([3.0, 0.0, 0.75, 0.25], [1.0; 4]); MAX_RESIDENT_VISIBILITY_INSTANCES - 2];
    candidates.extend([
        instance([-0.125, 0.125, 0.75, 0.75], [1.0, 0.0, 0.0, 1.0]),
        instance([-0.125, 0.125, 0.25, 0.75], [0.0, 1.0, 0.0, 1.0]),
    ]);
    let instances = ResidentVisibilityInstances::new(candidates)?;
    let view = |x| {
        VisibilityView::new([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [x, -0.125, 0.0, 1.0],
        ])
    };
    let frame = |visibility| Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(visibility),
    };
    let visible = view(0.125)?;
    let populated = frame(VisibilityFrame::with_mesh(visible, &mesh, &instances));
    let empty = frame(VisibilityFrame::with_mesh(view(32.0)?, &mesh, &instances));
    let switched = frame(VisibilityFrame::with_mesh(
        visible,
        &replacement,
        &instances,
    ));
    let sample = |pixels: &[u8], x, y| {
        let offset = ((y * extent.width + x) * 4) as usize;
        <[u8; 4]>::try_from(&pixels[offset..offset + 4]).unwrap()
    };
    let red = [255, 0, 0, 255];
    let clear = [0, 0, 0, 255];

    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                gpu_timing: true,
                validation: cfg!(target_os = "windows"),
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        assert!(target.timed_frame(empty)?.is_finite());
        let original = target.draw_rgba8(populated)?;
        assert_eq!(sample(&original, 8, 24), red);
        assert_eq!(sample(&original, 24, 8), clear);
        assert!(
            target
                .draw_rgba8(empty)?
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == clear)
        );
        assert_eq!(target.draw_rgba8(populated)?, original);

        assert!(target.timed_frame(switched)?.is_finite());
        let pixels = target.draw_rgba8(switched)?;
        assert_eq!(sample(&pixels, 8, 24), clear);
        assert_eq!(sample(&pixels, 24, 8), red);
        assert_eq!(target.draw_rgba8(populated)?, original);
    }
    Ok(())
}

#[test]
#[ignore = "requires native Vulkan with 4x MSAA and the validation layer on Windows"]
fn native_indexed_visibility_material_ranges_preserve_depth_and_cutout() -> Result<()> {
    let extent = Extent {
        width: 32,
        height: 32,
    };
    let corners = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    let indices = [0, 1, 2, 0, 2, 3];
    let surface = |depth, emission_u| {
        corners.map(|[x, y]| VisibilityMaterialVertex {
            position: [x, y, depth],
            color: [1.0; 4],
            uv: [1.5 + x * 0.5, 0.5],
            normal_roughness: [0.0, 0.0, -1.0, 1.5],
            emissive_occlusion: [1.0, 1.0, 1.0, 0.0],
            surface: [0.0, 0.0, 0.5, 0.0],
            occlusion_emissive_uv: [0.0, 0.0, emission_u, 0.5],
            ..VisibilityMaterialVertex::default()
        })
    };
    let mesh = VisibilityMesh::new_textured(
        [surface(0.75, 0.75), surface(0.25, 0.25)].concat(),
        [indices, indices.map(|index| index + 4)].concat(),
    )?;
    let plain = VisibilityMesh::new(
        corners.map(|[x, y]| [x, y, 0.5, 1.0]).to_vec(),
        indices.to_vec(),
    )?;
    let instances = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0.0, 0.0, 0.0, 1.0],
        color: [1.0; 4],
    }])?;
    let view = |x| {
        VisibilityView::with_eye(
            [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [x, 0.0, 0.0, 1.0],
            ],
            [0.0, 0.0, 1.0, 0.0],
        )
    };
    let visible = view(0.0)?;
    let culled = view(8.0)?;
    let probe = |pixels: &[u8], x| {
        let index = ((8 * extent.width + x) * 4) as usize;
        <[u8; 4]>::try_from(&pixels[index..index + 4]).unwrap()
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
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let black = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [0, 0, 0, 255])?;
        let wide = Extent {
            width: 2,
            height: 1,
        };
        let mask_upload = TextureUpload {
            extent: wide,
            format: TextureFormat::Rgba8Unorm,
            mips: &[vec![0, 0, 0, 0, 0, 0, 0, 255]],
        };
        let emission_upload = TextureUpload {
            extent: wide,
            format: TextureFormat::Rgba8Unorm,
            mips: &[vec![255, 0, 0, 255, 0, 255, 0, 255]],
        };
        assert!(target.upload_textures(&[])?.is_empty());
        assert!(
            target
                .upload_textures(&[
                    mask_upload,
                    TextureUpload {
                        mips: &[],
                        ..emission_upload
                    }
                ])
                .is_err()
        );
        let [mask_base, emission] = target.upload_textures(&[mask_upload, emission_upload])?[..]
        else {
            panic!("expected one Vulkan handle per batched texture");
        };
        let range = |first_vertex, alpha, base_color, base_sampler| {
            let mut samplers = [TextureSampler::default(); 5];
            samplers[0] = base_sampler;
            Draw {
                first_vertex,
                vertex_count: 6,
                alpha,
                texture: Some(DrawTexture::DetailedMaterial {
                    base_color,
                    metallic_roughness: black,
                    normal: black,
                    occlusion: black,
                    emissive: emission,
                    samplers,
                    separate_uvs: true,
                }),
            }
        };
        let draws = [
            range(
                0,
                AlphaMode::Mask,
                mask_base,
                TextureSampler {
                    address_u: TextureAddressMode::Repeat,
                    ..TextureSampler::default()
                },
            ),
            range(6, AlphaMode::Opaque, black, TextureSampler::default()),
        ];
        let frame = Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &draws,
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: Some(VisibilityFrame::with_mesh(visible, &mesh, &instances)),
        };
        let pixels = target.draw_rgba8(frame)?;
        println!(
            "{} {} indexed mask hole {:?}, retained {:?}",
            target.adapter_name(),
            anti_aliasing.as_str(),
            probe(&pixels, 8),
            probe(&pixels, 24),
        );
        assert_eq!(probe(&pixels, 8), [255, 0, 0, 255]);
        assert_eq!(probe(&pixels, 24), [0, 255, 0, 255]);
        assert!(
            target
                .draw_rgba8(Frame {
                    visibility: Some(VisibilityFrame::with_mesh(culled, &mesh, &instances)),
                    ..frame
                })?
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [0, 0, 0, 255])
        );
        assert_eq!(
            probe(
                &target.draw_rgba8(Frame {
                    draws: &[],
                    visibility: Some(VisibilityFrame::with_mesh(visible, &plain, &instances)),
                    ..frame
                })?,
                8,
            ),
            [255; 4]
        );
        assert_eq!(target.draw_rgba8(frame)?, pixels);
    }
    Ok(())
}
