use zeph_rhi::ScreenEdgeUniform;

use super::*;

#[test]
#[ignore = "requires Vulkan with timestamps and 4x MSAA"]
fn native_screen_edges_preserve_hdr_sprites_and_skip_inactive_frames() -> Result<()> {
    let extent = Extent {
        width: 64,
        height: 48,
    };
    let surface_vertex = |vertex: Vertex| LightingVertex {
        position: vertex.clip_position[..3].try_into().unwrap(),
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [0.25, 0.25, 0.25, 0.0],
        roughness: 0.5,
        emission: 1.0,
    };
    let front = quad([-0.5, 0.5], 0.55, [1.0; 4]).map(surface_vertex);
    let back = quad([-0.95, 0.85], 0.25, [1.0; 4]).map(|mut vertex| {
        vertex.clip_position[1] *= 0.35;
        surface_vertex(vertex)
    });
    let mesh = [front, back].concat();
    let sprite = quad([-0.8, -0.3], 0.8, [1.0; 4]);
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let mut uniforms: LightingUniforms = bytemuck::Zeroable::zeroed();
    uniforms.camera_matrix = identity;
    uniforms.light_matrix = identity;
    uniforms.sun[2] = 1.0;
    uniforms.view_depth = [0.0, 0.0, -1.0, 2.0];
    let edges = ScreenEdgeUniform {
        color_opacity: [1.0, 0.0, 0.0, 1.0],
        shape: [2.0, 0.035, 0.0, 0.0],
    };
    let pixel = |pixels: &[u8], x: usize, y: usize| {
        pixels.as_chunks::<4>().0[y * extent.width as usize + x]
    };
    let has_surface = |target: &VulkanOffscreen| {
        target
            .resources
            .lighting
            .as_ref()
            .is_some_and(Lighting::has_surface_targets)
    };
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Fxaa, AntiAliasing::Msaa4x] {
        let mut target = VulkanOffscreen::new_with_options(
            extent,
            Options {
                anti_aliasing,
                gpu_timing: true,
                validation: cfg!(target_os = "windows"),
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let texture = upload_texel(&mut target, TextureFormat::Rgba8Unorm, [0, 255, 0, 255])?;
        let draw = [Draw {
            first_vertex: 0,
            vertex_count: 6,
            texture: Some(DrawTexture::WorldSprite(texture)),
            alpha: AlphaMode::Opaque,
        }];
        let frame = |style| Frame {
            clear: [0.0, 0.0, 0.0, 1.0],
            vertices: &sprite,
            material_details: &[],
            material_uvs: &[],
            draws: &draw,
            lighting: Some(LightingFrame {
                vertices: &mesh,
                uniforms: LightingUniforms {
                    screen_edges: style,
                    ..uniforms
                },
                environment: None,
                material_decals: None,
                radiance_3d: None,
            }),
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        let off = target.draw_rgba8(frame(ScreenEdgeUniform::default()))?;
        assert!(!has_surface(&target));
        assert_eq!(target.last_lighting_timings().unwrap()[4], 0.0);
        let on = target.draw_rgba8(frame(edges))?;
        assert!(has_surface(&target));
        assert!(target.last_lighting_timings().unwrap()[4] > 0.0);
        for y in [12, 20] {
            let outline = pixel(&on, 47, y);
            assert!(outline[0] > outline[1], "{anti_aliasing:?} {outline:?}");
            assert_ne!(outline, pixel(&off, 47, y));
            assert_eq!(pixel(&on, 34, y), pixel(&off, 34, y));
            assert_eq!(pixel(&on, 53, y), pixel(&off, 53, y));
        }
        assert_ne!(pixel(&off, 53, 12), pixel(&off, 53, 20));
        let front_sprite = pixel(&on, 16, 12);
        assert!(front_sprite[1] > front_sprite[0]);
        assert_eq!(front_sprite, pixel(&off, 16, 12));
        assert_eq!(target.draw_rgba8(frame(ScreenEdgeUniform::default()))?, off);
        assert!(!has_surface(&target));
        assert_eq!(target.last_lighting_timings().unwrap()[4], 0.0);
        assert_eq!(target.draw_rgba8(frame(edges))?, on);
        let standard = Frame {
            lighting: None,
            vertices: &[],
            draws: &[],
            ..frame(edges)
        };
        target.draw_rgba8(standard)?;
        assert!(!has_surface(&target));
    }
    Ok(())
}
