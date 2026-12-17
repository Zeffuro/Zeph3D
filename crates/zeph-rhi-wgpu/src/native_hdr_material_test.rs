use anyhow::Result;
use zeph_rhi::{
    AlphaMode, AntiAliasing, AoUniform, Draw, DrawTexture, Extent, Frame, LightingFrame,
    LightingUniforms, LightingVertex, MaterialDetailVertex, MaterialUvVertex, Options,
    ShadowCascadeUniform, TextureAddressMode, TextureFormat, TextureHandle, TextureSampler,
    TextureUpload, Vertex,
};

use crate::WgpuOffscreen;

mod composition;
mod local_shadows;

const SIZE: Extent = Extent {
    width: 96,
    height: 48,
};
const BLACK: [u8; 4] = [0, 0, 0, 255];

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_hdr_materials_preserve_alpha_depth_and_shadow_cascades() -> Result<()> {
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
        check_materials(&mut target)?;
    }
    Ok(())
}

fn check_materials(target: &mut WgpuOffscreen) -> Result<()> {
    let masked = upload(target, &[[0, 0, 0, 255], [0, 0, 0, 0]])?;
    let translucent = upload(target, &[[0, 0, 0, 128]])?;
    let black = upload(target, &[[0, 0, 0, 255]])?;
    let light_pixels = [[255, 0, 0, 255], [0, 0, 255, 255]];
    let emissive = upload(target, &light_pixels)?;
    let left = [-0.9, -0.26];
    let right = [0.15, 0.9];
    let legacy = quad(left, 0.25).map(|[x, y, z, _]| LightingVertex {
        position: [x, y, z],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.0, 1.0, 0.0, 0.0],
        roughness: 0.5,
        emission: 1.0,
    });
    let layers = [
        (left, 0.75, AlphaMode::Mask, masked, 1.25),
        (left, 0.125, AlphaMode::Blend, translucent, 1.75),
        (right, 0.65, AlphaMode::Blend, translucent, 1.25),
        (right, 0.65, AlphaMode::Blend, translucent, 1.75),
    ];
    let mut vertices = Vec::new();
    let mut details = Vec::new();
    let mut uvs = Vec::new();
    let mut draws = Vec::new();
    for (bounds, z, alpha, base, emissive_u) in layers {
        draws.push(material_draw(
            vertices.len() as u32,
            alpha,
            base,
            black,
            emissive,
        ));
        vertices.extend(quad(bounds, z).map(|[x, y, z, u]| Vertex {
            clip_position: [x, y, z, 1.0],
            color: [0.0, 0.0, 0.0, 1.0],
            uv: [u, 0.5],
            normal_roughness: [0.0, 0.0, 1.0, 1.5],
            view_metallic: [1.0, alpha.lighting_code(), 0.0, 0.0],
        }));
        details.extend(
            [MaterialDetailVertex {
                emissive_occlusion: [1.0; 4],
                alpha_cutoff: 0.5,
                ..Default::default()
            }; 6],
        );
        uvs.extend(
            [MaterialUvVertex {
                emissive: [emissive_u, 0.5],
                ..Default::default()
            }; 6],
        );
    }
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let uniforms = LightingUniforms {
        camera_matrix: identity,
        light_matrix: identity,
        eye: [0.0, 0.0, 1.0, 1.0],
        sun: [0.0, 0.0, 1.0, 0.0],
        settings: [2.0, 0.0, 0.0, 0.0],
        local_light_count: [0; 4],
        local_lights: Default::default(),
        fog: Default::default(),
        bloom: [0.0; 4],
        grade: Default::default(),
        ao: Default::default(),
        view_depth: [0.0, 0.0, -1.0, 8.0],
        height_fog: Default::default(),
        local_shadows: Default::default(),
        sky_matrix: Default::default(),
        environment_irradiance: Default::default(),
        grade_ranges: Default::default(),
        screen_edges: Default::default(),
        shadow_cascades: ShadowCascadeUniform {
            far_matrix: identity,
            depth: [3.0, 4.0, 9.0, 10.0],
            bias: [0.001, 0.001, 0.0, 0.0],
        },
    };
    let frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &vertices,
        material_details: &details,
        material_uvs: &uvs,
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
    let reference = target.draw_rgba8(Frame {
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        ..frame
    })?;
    let image = target.draw_rgba8(frame)?;
    assert_eq!(pixel(&image, 10), [252, 0, 0, 255]);
    assert_eq!(pixel(&image, 30), pixel(&reference, 30));
    let alpha = 128.0 / 255.0;
    let expected = [
        resolved(4.0 * alpha * (1.0 - alpha)),
        0,
        resolved(4.0 * alpha),
        255,
    ];
    let blend = pixel(&image, 73);
    assert!(
        blend
            .iter()
            .zip(expected)
            .all(|(&actual, expected)| actual.abs_diff(expected) <= 1),
        "HDR blended pixel {blend:?}, expected {expected:?}"
    );

    check_decal_receivers(target, frame, black, &image)?;
    let mut diagnostic = frame;
    diagnostic.lighting.as_mut().unwrap().uniforms.settings[2] = 1.0;
    let atlas = target.draw_rgba8(diagnostic)?;
    for tile in [0, 48] {
        assert_eq!(pixel(&atlas, tile + 6), [225, 225, 225, 255]);
        assert_eq!(pixel(&atlas, tile + 14), [137, 137, 137, 255]);
        assert_eq!(pixel(&atlas, tile + 34), BLACK);
    }
    let mut reversed = vertices.clone();
    for triangle in reversed[..6].as_chunks_mut::<3>().0 {
        triangle.swap(1, 2);
    }
    let back = target.draw_rgba8(Frame {
        vertices: &reversed,
        ..diagnostic
    })?;
    for tile in [0, 48] {
        assert_eq!(pixel(&back, tile + 6), [137, 137, 137, 255]);
    }

    let ao_frame = Frame {
        lighting: Some(LightingFrame {
            environment: None,
            radiance_3d: None,
            material_decals: None,
            uniforms: LightingUniforms {
                ao: AoUniform {
                    settings: [1.0, 1.0, 0.0, 0.0],
                },
                ..uniforms
            },
            vertices: &legacy,
        }),
        ..frame
    };
    let ao = target.draw_rgba8(ao_frame)?;
    assert!(target.last_lighting_timings().unwrap()[4] > 0.0);
    assert_eq!(pixel(&ao, 10), pixel(&image, 10));
    assert_eq!(pixel(&ao, 73), blend);
    check_ao_caster(target, ao_frame, right)?;

    target.unload_texture(emissive)?;
    let error = target.draw_rgba8(frame).unwrap_err();
    assert!(error.to_string().contains("invalid wgpu texture handle"));
    let replacement = upload(target, &light_pixels)?;
    assert_ne!(replacement, emissive);
    let updated = layers
        .iter()
        .zip(&draws)
        .map(|(&(_, _, alpha, base, _), draw)| {
            material_draw(draw.first_vertex, alpha, base, black, replacement)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        target.draw_rgba8(Frame {
            draws: &updated,
            ..frame
        })?,
        image
    );
    Ok(())
}

fn check_decal_receivers(
    target: &mut WgpuOffscreen,
    frame: Frame<'_>,
    data_atlas: TextureHandle,
    original: &[u8],
) -> Result<()> {
    use bytemuck::Zeroable;
    use zeph_rhi::{MaterialDecalFrame, MaterialDecalTiles, MaterialDecalUniform};

    let color_atlas = target.upload_texture(TextureUpload {
        extent: Extent {
            width: 1,
            height: 1,
        },
        format: TextureFormat::Rgba8Srgb,
        mips: &[vec![0, 255, 0, 255]],
    })?;
    let mut stamps = MaterialDecalUniform::zeroed();
    stamps.count_and_grid = [1, 5, 3, 2];
    stamps.rects[0] = [0, 0, 1, 1];
    let stamp = &mut stamps.projectors[0];
    stamp.local_from_world = glam::Mat4::IDENTITY.to_cols_array_2d();
    stamp.direction = [0.0, 0.0, 1.0, 0.0];
    stamp.weights = [1.0; 4];
    stamp.color = [0, 1, 1, 1];
    stamp.emission = stamp.color;
    let mut tiles = MaterialDecalTiles::zeroed();
    for enabled in [false, true] {
        if enabled {
            tiles.masks[0][..3].fill(0x0001_0001);
        }
        let mut scene = frame;
        scene.lighting.as_mut().unwrap().material_decals = Some(MaterialDecalFrame {
            color_atlas,
            data_atlas,
            projectors: &stamps,
            tiles: &tiles,
            grid_extent: SIZE,
        });
        let image = target.draw_rgba8(scene)?;
        if enabled {
            let masked = pixel(&image, 10);
            assert!(masked[1] > masked[0]);
            assert_eq!(pixel(&image, 73), pixel(original, 73));
        } else {
            assert_eq!(image, original);
        }
    }
    target.unload_texture(color_atlas)?;
    Ok(())
}

fn check_ao_caster(target: &mut WgpuOffscreen, frame: Frame<'_>, right: [f32; 2]) -> Result<()> {
    let receiver = quad([-0.4, right[1]], 0.25).map(|[x, y, z, _]| LightingVertex {
        position: [x, y, z],
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.0; 4],
        roughness: 0.5,
        emission: 0.0,
    });
    let mut lighting = frame.lighting.unwrap();
    lighting.vertices = &receiver;
    lighting.uniforms.settings[2] = 9.0;
    lighting.uniforms.ao.settings[1] = 4.0;
    let empty = Frame {
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(lighting),
        ..frame
    };
    let open = target.draw_rgba8(empty)?;
    let draw = [Draw {
        first_vertex: 0,
        ..frame.draws[2]
    }];
    let blended = Frame {
        vertices: &frame.vertices[12..18],
        material_details: &frame.material_details[12..18],
        material_uvs: &frame.material_uvs[12..18],
        draws: &draw,
        ..empty
    };
    let blend = target.draw_rgba8(blended)?;
    let mut solid_vertices: [Vertex; 6] = blended.vertices.try_into().unwrap();
    for vertex in &mut solid_vertices {
        vertex.view_metallic[1] = AlphaMode::Opaque.lighting_code();
    }
    let solid_draw = [Draw {
        alpha: AlphaMode::Opaque,
        ..draw[0]
    }];
    let solid = target.draw_rgba8(Frame {
        vertices: &solid_vertices,
        draws: &solid_draw,
        ..blended
    })?;
    let probe = 52;
    assert_eq!(pixel(&blend, probe), pixel(&open, probe));
    assert!(pixel(&solid, probe)[0] < pixel(&open, probe)[0]);
    Ok(())
}

fn material_draw(
    first_vertex: u32,
    alpha: AlphaMode,
    base_color: TextureHandle,
    black: TextureHandle,
    emissive: TextureHandle,
) -> Draw {
    let mut samplers = [TextureSampler::default(); 5];
    samplers[4].address_u = TextureAddressMode::Repeat;
    Draw {
        first_vertex,
        vertex_count: 6,
        texture: Some(DrawTexture::DetailedMaterial {
            base_color,
            metallic_roughness: black,
            normal: black,
            occlusion: black,
            emissive,
            samplers,
            separate_uvs: true,
        }),
        alpha,
    }
}

fn quad([left, right]: [f32; 2], z: f32) -> [[f32; 4]; 6] {
    let points = [
        [left, -0.7, z, 0.0],
        [right, -0.7, z, 1.0],
        [right, 0.7, z, 1.0],
        [left, 0.7, z, 0.0],
    ];
    [0, 1, 2, 0, 2, 3].map(|index| points[index])
}

fn upload(target: &mut WgpuOffscreen, texels: &[[u8; 4]]) -> Result<TextureHandle> {
    target.upload_texture(TextureUpload {
        extent: Extent {
            width: texels.len() as u32,
            height: 1,
        },
        format: TextureFormat::Rgba8Unorm,
        mips: &[texels.as_flattened().to_vec()],
    })
}

fn pixel(bytes: &[u8], x: usize) -> [u8; 4] {
    bytes.as_chunks::<4>().0[24 * SIZE.width as usize + x]
}

fn resolved(linear: f32) -> u8 {
    let filmic = (linear * (2.51 * linear + 0.03) / (linear * (2.43 * linear + 0.59) + 0.14))
        .clamp(0.0, 1.0);
    ((1.055 * filmic.powf(1.0 / 2.4) - 0.055) * 255.0).round() as u8
}
