use anyhow::Result;
use zeph_rhi::{
    AlphaMode, AntiAliasing, Draw, DrawTexture, Extent, Frame, LightingFrame, LightingUniforms,
    LightingVertex, Options, ScreenEdgeUniform, TextureFormat, TextureUpload, Vertex,
};

use crate::{NATIVE_GPU_TEST, WgpuOffscreen, WgpuViewport};

const SIZE: Extent = Extent {
    width: 64,
    height: 48,
};

#[test]
#[ignore = "requires a native wgpu adapter"]
fn native_screen_edges_ink_visible_meshes_behind_sprites() -> Result<()> {
    let _gpu = NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let rear = quad([[-0.88, 0.88], [-0.88, 0.88]], [0.2; 2]);
    let front = quad([[-0.5, 0.25], [-0.65, 0.65]], [0.8; 2]);
    let meshes = [rear, front].concat();
    let crease = [
        quad([[-0.65, 0.0], [-0.65, 0.65]], [0.2; 2]),
        quad([[0.0, 0.6], [-0.65, 0.65]], [0.2, 0.8]),
    ]
    .concat();
    let sprite = quad([[-0.65, 0.55], [-0.16, 0.16]], [0.9; 2]).map(|vertex| {
        let [x, y, z] = vertex.position;
        Vertex {
            clip_position: [x, y, z, 1.0],
            color: [1.0; 4],
            uv: [0.5; 2],
            ..Default::default()
        }
    });
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(u8::from(i == j))));
    let mut lighting = LightingFrame {
        vertices: &meshes,
        environment: None,
        radiance_3d: None,
        material_decals: None,
        uniforms: LightingUniforms {
            camera_matrix: identity,
            light_matrix: identity,
            view_depth: [0.0, 0.0, -1.0, 2.0],
            eye: [0.0, 0.0, 2.0, 1.0],
            sun: [0.0, 0.0, 1.0, 0.0],
            ..bytemuck::Zeroable::zeroed()
        },
    };
    let style = ScreenEdgeUniform {
        color_opacity: [0.0, 0.0, 0.0, 1.0],
        shape: [3.0, 0.03, 0.0, 0.0],
    };
    for anti_aliasing in [AntiAliasing::Off, AntiAliasing::Fxaa, AntiAliasing::Msaa4x] {
        let mut target = WgpuOffscreen::new_with_options(
            SIZE,
            Options {
                anti_aliasing,
                validation: true,
                gpu_timing: true,
            },
        )?;
        assert_eq!(target.anti_aliasing(), anti_aliasing);
        let texture = target.upload_texture(TextureUpload {
            extent: Extent {
                width: 1,
                height: 1,
            },
            format: TextureFormat::Rgba8Unorm,
            mips: &[vec![0, 255, 0, 255]],
        })?;
        let draws = [Draw {
            first_vertex: 0,
            vertex_count: 6,
            texture: Some(DrawTexture::WorldCutoutSprite(texture)),
            alpha: AlphaMode::Opaque,
        }];
        let frame = |lighting| Frame {
            clear: [0.05, 0.05, 0.05, 1.0],
            vertices: &sprite,
            material_details: &[],
            material_uvs: &[],
            draws: &draws,
            lighting: Some(lighting),
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        };
        lighting.uniforms.screen_edges = ScreenEdgeUniform::default();
        let off = target.draw_rgba8(frame(lighting))?;
        assert_eq!(target.last_lighting_timings().unwrap()[4], 0.0);
        lighting.uniforms.screen_edges = style;
        let on = target.draw_rgba8(frame(lighting))?;
        assert!(target.last_lighting_timings().unwrap()[4] > 0.0);
        assert!(i32::from(pixel(&off, 38, 12)[0]) - i32::from(pixel(&on, 38, 12)[0]) > 30);
        assert_eq!(pixel(&on, 38, 24), pixel(&off, 38, 24));
        assert_eq!(pixel(&on, 30, 12), pixel(&off, 30, 12));
        assert_eq!(pixel(&on, 2, 12), pixel(&off, 2, 12));
        if anti_aliasing == AntiAliasing::Off {
            let render = &target.render;
            let mut viewport = WgpuViewport::new_with_anti_aliasing(
                &render.adapter,
                &render.device,
                &render.queue,
                SIZE,
                anti_aliasing,
            )?;
            let viewport_frame = |lighting| Frame {
                vertices: &[],
                draws: &[],
                ..frame(lighting)
            };
            let enabled = viewport.draw_with_diagnostics(viewport_frame(lighting), 0)?;
            let mut disabled = lighting;
            disabled.uniforms.screen_edges = ScreenEdgeUniform::default();
            let disabled = viewport.draw_with_diagnostics(viewport_frame(disabled), 1)?;
            assert!(enabled.passes.contains(&"HDR opaque surface"));
            assert!(!disabled.passes.contains(&"HDR opaque surface"));
            assert_eq!(enabled.draw_calls, disabled.draw_calls + 2);
        }
        lighting.uniforms.screen_edges = ScreenEdgeUniform::default();
        assert_eq!(target.draw_rgba8(frame(lighting))?, off);

        lighting.uniforms.settings[2] = 2.0;
        let debug = target.draw_rgba8(frame(lighting))?;
        lighting.uniforms.screen_edges = style;
        assert_eq!(target.draw_rgba8(frame(lighting))?, debug);
        assert_eq!(target.last_lighting_timings().unwrap()[4], 0.0);

        lighting.uniforms.settings[2] = 0.0;
        lighting.uniforms.screen_edges.shape = [3.0, 1.0, 0.0, 0.0];
        let crease_frame = LightingFrame {
            vertices: &crease,
            ..lighting
        };
        let depth_only = target.draw_rgba8(frame(crease_frame))?;
        let mut with_crease = crease_frame;
        with_crease.uniforms.screen_edges.shape[2] = 25.0;
        let crease_ink = target.draw_rgba8(frame(with_crease))?;
        assert!(
            i32::from(pixel(&depth_only, 32, 12)[0]) - i32::from(pixel(&crease_ink, 32, 12)[0])
                > 30
        );
        assert_eq!(pixel(&crease_ink, 42, 12), pixel(&depth_only, 42, 12));
    }
    Ok(())
}

fn quad(
    [[left, right], [bottom, top]]: [[f32; 2]; 2],
    [near, far]: [f32; 2],
) -> [LightingVertex; 6] {
    [
        [left, bottom, near],
        [right, bottom, far],
        [right, top, far],
        [left, bottom, near],
        [right, top, far],
        [left, top, near],
    ]
    .map(|position| LightingVertex {
        position,
        normal: [0.0, 0.0, 1.0],
        albedo_metallic: [1.0, 1.0, 1.0, 0.0],
        roughness: 0.7,
        emission: 1.0,
    })
}

fn pixel(bytes: &[u8], x: usize, y: usize) -> [u8; 4] {
    let offset = 4 * (y * SIZE.width as usize + x);
    bytes[offset..offset + 4].try_into().unwrap()
}
