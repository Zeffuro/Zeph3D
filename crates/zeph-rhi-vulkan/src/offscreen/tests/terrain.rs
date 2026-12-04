use bytemuck::Zeroable;
use zeph_rhi::{AoUniform, TerrainPaint, TerrainPaintUniforms};

use super::*;

#[test]
#[ignore = "requires native Vulkan and the validation layer on Windows"]
fn native_terrain_paints_only_the_flat_prefix_and_survives_texture_replacement() -> Result<()> {
    let mut target = VulkanOffscreen::new_with_options(
        Extent {
            width: 16,
            height: 8,
        },
        Options {
            validation: cfg!(target_os = "windows"),
            ..Options::default()
        },
    )?;
    println!("Offscreen Vulkan on {}", target.adapter_name());
    let red = [1.0, 0.0, 0.0, 1.0];
    let green = [0.0, 1.0, 0.0, 1.0];
    let black = [0.0, 0.0, 0.0, 1.0];
    let vertices = [quad([-1.0, 0.0], 0.5, black), quad([0.0, 1.0], 0.5, green)].concat();
    let mut reference = vertices.clone();
    for vertex in &mut reference[..6] {
        vertex.color = red;
    }

    let uploaded = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [255, 0, 0, 0])?;
    let uniforms = TerrainPaintUniforms {
        origin_and_inverse_cell: [0.0, 0.0, 1.0, 0.0],
        size_and_layers: [2, 2, 1, 0],
        inverse_tile_sizes: [[1.0, 1.0, 0.0, 0.0]; 4],
        layer_colors: [[0.0; 4]; 4],
        weights: [[[1.0, 0.0, 0.0, 0.0]; zeph_rhi::MAX_TERRAIN_PAINT_AXIS];
            zeph_rhi::MAX_TERRAIN_PAINT_AXIS],
    };
    let paint = TerrainPaint {
        vertices: 6,
        uniforms: &uniforms,
        textures: [uploaded; 4],
    };
    let frame = Frame {
        clear: black,
        vertices: &vertices,
        material_details: &[],
        material_uvs: &[],
        draws: &[Draw {
            first_vertex: 0,
            vertex_count: 12,
            texture: None,
            alpha: AlphaMode::Opaque,
        }],
        lighting: None,
        visibility: None,
        project_surfaces: &[],
        terrain: Some(paint),
        radiance_2d: None,
    };
    let plain = Frame {
        terrain: None,
        ..frame
    };
    let baseline = target.draw_rgba8(plain)?;
    let expected = target.draw_rgba8(Frame {
        vertices: &reference,
        ..plain
    })?;
    assert_ne!(baseline, expected);
    assert_eq!(target.draw_rgba8(frame)?, expected);
    let muted = TerrainPaintUniforms {
        size_and_layers: [2, 2, 2, 0],
        ..uniforms
    };
    assert_eq!(
        target.draw_rgba8(Frame {
            terrain: Some(TerrainPaint {
                uniforms: &muted,
                ..paint
            }),
            ..frame
        })?,
        baseline
    );

    let lit = |vertices: &[Vertex]| {
        vertices
            .iter()
            .map(|vertex| LightingVertex {
                position: vertex.clip_position[..3].try_into().unwrap(),
                normal: [0.0, 0.0, 1.0],
                albedo_metallic: [vertex.color[0], vertex.color[1], vertex.color[2], 0.0],
                roughness: 0.5,
                emission: 1.0,
            })
            .collect::<Vec<_>>()
    };
    let world = lit(&vertices);
    let reference = lit(&reference);
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let hdr = Frame {
        vertices: &[],
        draws: &[],
        ..frame
    };
    for ao in [
        AoUniform::default(),
        AoUniform {
            settings: [0.75, 1.0, 0.0, 0.0],
        },
    ] {
        let lighting = LightingFrame {
            vertices: &world,
            uniforms: LightingUniforms {
                camera_matrix: identity,
                light_matrix: identity,
                eye: [0.0, 0.0, 1.0, 1.0],
                sun: [0.0, 0.0, 1.0, 1.0],
                ao,
                ..LightingUniforms::zeroed()
            },
            environment: None,
            material_decals: None,
            radiance_3d: None,
        };
        let rendered = Frame {
            lighting: Some(lighting),
            ..hdr
        };
        let solid = Frame {
            terrain: None,
            ..rendered
        };
        let expected = target.draw_rgba8(Frame {
            lighting: Some(LightingFrame {
                vertices: &reference,
                ..lighting
            }),
            ..solid
        })?;
        assert_ne!(target.draw_rgba8(solid)?, expected);
        assert_eq!(target.draw_rgba8(rendered)?, expected);
        if ao.settings[1] == 0.0 {
            resize_output(
                &mut target,
                vk::Extent2D {
                    width: 32,
                    height: 16,
                },
            )?;
        }
    }

    target.unload_texture(uploaded)?;
    let error = target.draw_rgba8(frame).unwrap_err();
    assert!(error.to_string().contains("invalid Vulkan texture handle"));
    let replacement = upload_texel(&mut target, TextureFormat::Rgba8Srgb, [0, 0, 255, 255])?;
    let replaced = target.draw_rgba8(Frame {
        terrain: Some(TerrainPaint {
            textures: [replacement; 4],
            ..paint
        }),
        ..frame
    })?;
    let mut blue = vertices.clone();
    for vertex in &mut blue[..6] {
        vertex.color = [0.0, 0.0, 1.0, 1.0];
    }
    assert_eq!(
        target.draw_rgba8(Frame {
            vertices: &blue,
            ..plain
        })?,
        replaced
    );
    Ok(())
}
