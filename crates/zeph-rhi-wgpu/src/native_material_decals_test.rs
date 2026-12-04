use anyhow::{Context, Result};
use bytemuck::Zeroable;
use glam::Mat4;
use zeph_rhi::{
    AntiAliasing, Extent, Frame, HdrMotion, LightingFrame, LightingUniforms, LightingVertex,
    MaterialDecalFrame, MaterialDecalTiles, MaterialDecalUniform, MotionVertex, Options,
    TemporalInput, TextureFormat, TextureHandle, TextureUpload,
};

use crate::WgpuOffscreen;

const SIZE: Extent = Extent {
    width: 64,
    height: 64,
};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_material_decals_bind_retire_and_reset_temporal_history() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Msaa4x, AntiAliasing::Taa] {
        let mut target = WgpuOffscreen::new_with_options(
            SIZE,
            Options {
                anti_aliasing,
                validation: true,
                gpu_timing: false,
            },
        )?;
        check_material_decal(&mut target, anti_aliasing)?;
        println!("{} {}", target.adapter_name(), anti_aliasing.as_str());
    }
    Ok(())
}

fn check_material_decal(target: &mut WgpuOffscreen, anti_aliasing: AntiAliasing) -> Result<()> {
    let ordinary_aa = if anti_aliasing == AntiAliasing::Taa {
        AntiAliasing::Off
    } else {
        anti_aliasing
    };
    assert_eq!(target.anti_aliasing(), ordinary_aa);
    let color_atlas = upload(target, [235, 32, 19, 255], TextureFormat::Rgba8Srgb)?;
    let data_atlas = upload(target, [241, 128, 176, 255], TextureFormat::Rgba8Unorm)?;
    let vertices = [
        [-0.9, -0.9],
        [0.9, -0.9],
        [0.9, 0.9],
        [-0.9, -0.9],
        [0.9, 0.9],
        [-0.9, 0.9],
    ]
    .map(|[x, y]| LightingVertex {
        position: [x, y, 0.5],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.1, 0.55, 0.14, 0.0],
        roughness: 0.5,
        emission: 0.75,
    });
    let frame = scene(&vertices);
    let mut stamps = MaterialDecalUniform::zeroed();
    stamps.count_and_grid = [1, 5, 2, 2];
    stamps.projectors[0].local_from_world =
        Mat4::from_scale(glam::vec3(2.0, 2.0, 1.0)).to_cols_array_2d();
    stamps.projectors[0].direction = [0.0, 0.0, 1.0, 0.0];
    stamps.projectors[0].weights = [1.0; 4];
    stamps.projectors[0].color = [0, 1, 1, 1];
    stamps.projectors[0].normal = [1, 1, 1, 1];
    stamps.rects[0] = [0, 0, 1, 1];
    stamps.rects[1] = [0, 0, 1, 1];
    let mut tiles = MaterialDecalTiles::zeroed();
    tiles.masks[0][..2].fill(0x0001_0001);
    let material = MaterialDecalFrame {
        color_atlas,
        data_atlas,
        projectors: &stamps,
        tiles: &tiles,
        grid_extent: SIZE,
    };
    let active = with_decal(frame, material);
    let standard = target.draw_rgba8(frame)?;
    let stamped = target.draw_rgba8(active)?;
    assert!(pixel(&standard, 32, 32)[1] > pixel(&standard, 32, 32)[0]);
    assert!(pixel(&stamped, 32, 32)[0] > pixel(&stamped, 32, 32)[1]);
    assert_eq!(pixel(&stamped, 8, 32), pixel(&standard, 8, 32));
    let mut mismatched_grid = stamps;
    mismatched_grid.count_and_grid[2] += 1;
    let no_candidates = MaterialDecalTiles::zeroed();
    let retiled = with_decal(
        frame,
        MaterialDecalFrame {
            projectors: &mismatched_grid,
            grid_extent: Extent {
                width: 96,
                height: 64,
            },
            tiles: &no_candidates,
            ..material
        },
    );
    assert_eq!(target.draw_rgba8(retiled)?, stamped);
    assert_eq!(target.draw_rgba8(frame)?, standard);
    if anti_aliasing == AntiAliasing::Taa {
        let mut moved = stamps;
        moved.projectors[0].local_from_world[3][0] = -1.45;
        let moved = with_decal(
            frame,
            MaterialDecalFrame {
                projectors: &moved,
                ..material
            },
        );
        for (frame, expected) in [(active, 1), (retiled, 2), (active, 3)] {
            let (_, history) = target.draw_with_temporal(frame, None, true, false)?;
            assert_eq!(history, Some(expected));
            assert_eq!(target.anti_aliasing(), AntiAliasing::Taa);
        }
        let (image, history) = target.draw_with_temporal(moved, None, true, true)?;
        assert_eq!(history, Some(1));
        assert_eq!(
            pixel(
                &image.context("missing material decal temporal image")?,
                32,
                32
            ),
            pixel(&standard, 32, 32)
        );
        assert_eq!(
            target.draw_with_temporal(moved, None, true, false)?.1,
            Some(2)
        );
        assert_eq!(
            target.draw_with_temporal(frame, None, true, false)?.1,
            Some(1)
        );
        let mut shifted_vertices = vertices;
        for vertex in &mut shifted_vertices {
            vertex.position[0] += 0.125;
        }
        let shifted = with_decal(scene(&shifted_vertices), material);
        let render_shift = |target: &mut WgpuOffscreen, history_valid| -> Result<_> {
            for (scene, current, validity, expected) in [
                (active, &vertices, 1, 1),
                (shifted, &shifted_vertices, history_valid, 2),
            ] {
                let clip = |vertex: LightingVertex| {
                    let [x, y, z] = vertex.position;
                    [x, y, z, 1.0]
                };
                let flat = std::array::from_fn::<_, 6, _>(|i| MotionVertex {
                    current_clip: clip(current[i]),
                    previous_clip: clip(vertices[i]),
                    history_valid: validity,
                });
                let motion = TemporalInput::Hdr(HdrMotion {
                    flat: &flat,
                    materials: &[],
                });
                let (image, history) =
                    target.draw_with_temporal(scene, Some(motion), expected != 1, expected == 2)?;
                assert_eq!(history, Some(expected));
                if expected == 2 {
                    return image.context("missing streamed HDR motion decal image");
                }
            }
            unreachable!("streamed shift must capture its second phase")
        };
        let with_history = render_shift(target, 1)?;
        let without_history = render_shift(target, 0)?;
        for x in [14, 18, 32, 45, 50] {
            assert_eq!(pixel(&with_history, x, 32), pixel(&stamped, x, 32));
            assert_eq!(pixel(&without_history, x, 32), pixel(&stamped, x, 32));
        }
        for x in [16, 48] {
            assert_eq!(pixel(&with_history, x, 32), pixel(&without_history, x, 32));
        }
        println!(
            "moving receiver across color/normal boundary at identical jitter: left {:?} vs fresh {:?}, right {:?} vs fresh {:?}",
            pixel(&with_history, 16, 32),
            pixel(&without_history, 16, 32),
            pixel(&with_history, 48, 32),
            pixel(&without_history, 48, 32),
        );
    }
    target.unload_texture(color_atlas)?;
    assert!(target.draw_rgba8(active).is_err());
    assert_eq!(target.draw_rgba8(frame)?, standard);
    Ok(())
}

fn upload(
    target: &mut WgpuOffscreen,
    pixel: [u8; 4],
    format: TextureFormat,
) -> Result<TextureHandle> {
    target.upload_texture(TextureUpload {
        extent: Extent {
            width: 1,
            height: 1,
        },
        format,
        mips: &[pixel.to_vec()],
    })
}

fn with_decal<'a>(mut frame: Frame<'a>, decal: MaterialDecalFrame<'a>) -> Frame<'a> {
    frame.lighting.as_mut().unwrap().material_decals = Some(decal);
    frame
}

fn pixel(bytes: &[u8], x: usize, y: usize) -> [u8; 4] {
    bytes[(y * SIZE.width as usize + x) * 4..][..4]
        .try_into()
        .unwrap()
}

fn scene(vertices: &[LightingVertex]) -> Frame<'_> {
    Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            vertices,
            uniforms: LightingUniforms {
                camera_matrix: Mat4::IDENTITY.to_cols_array_2d(),
                light_matrix: Mat4::IDENTITY.to_cols_array_2d(),
                eye: [0.0, 0.0, 1.0, 1.0],
                sun: [0.0, 0.0, 1.0, 0.7],
                local_light_count: [0, 1, 0, 0],
                view_depth: [0.0, 0.0, -1.0, 8.0],
                grade: Default::default(),
                ..LightingUniforms::zeroed()
            },
        }),
        visibility: None,
        radiance_2d: None,
        terrain: None,
        project_surfaces: &[],
    }
}
