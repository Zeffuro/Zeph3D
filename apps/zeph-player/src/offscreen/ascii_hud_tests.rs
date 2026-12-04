use zeph_rhi::{AlphaMode, Draw, DrawTexture, LightingFrame, LightingUniforms, Vertex};

use super::*;

const SIZE: Extent = Extent {
    width: 27,
    height: 13,
};

fn quad(left: u32, top: u32, right: u32, bottom: u32, color: [f32; 4]) -> [Vertex; 6] {
    let left = 2.0 * left as f32 / SIZE.width as f32 - 1.0;
    let right = 2.0 * right as f32 / SIZE.width as f32 - 1.0;
    let top = 1.0 - 2.0 * top as f32 / SIZE.height as f32;
    let bottom = 1.0 - 2.0 * bottom as f32 / SIZE.height as f32;
    [
        [left, top],
        [right, top],
        [right, bottom],
        [left, top],
        [right, bottom],
        [left, bottom],
    ]
    .map(|[x, y]| Vertex {
        clip_position: [x, y, 0.1, 1.0],
        color,
        uv: [0.5; 2],
        ..Default::default()
    })
}

fn panel(target: &mut Offscreen) -> Result<Vec<u8>> {
    let vertices = [
        quad(3, 2, 22, 10, [0.05, 0.2, 0.7, 1.0]),
        quad(5, 4, 9, 8, [1.0, 0.0, 0.0, 1.0]),
        quad(13, 4, 18, 8, [0.0, 1.0, 1.0, 1.0]),
    ]
    .concat();
    let [white] = target
        .upload_textures(&[TextureUpload {
            extent: Extent {
                width: 1,
                height: 1,
            },
            format: TextureFormat::Rgba8Srgb,
            mips: &[vec![255, 255, 255, 128]],
        }])?
        .try_into()
        .expect("single HUD texture");
    let draws = [
        (0, DrawTexture::ScreenOverlay(None), AlphaMode::Opaque),
        (6, DrawTexture::ScreenOverlay(Some(white)), AlphaMode::Blend),
        (
            12,
            DrawTexture::FilteredScreenOverlay(white),
            AlphaMode::Opaque,
        ),
    ]
    .map(|(first_vertex, texture, alpha)| Draw {
        first_vertex,
        vertex_count: 6,
        texture: Some(texture),
        alpha,
    });
    let lighting = Some(LightingFrame {
        radiance_3d: None,
        material_decals: None,
        vertices: &[],
        environment: None,
        uniforms: LightingUniforms {
            camera_matrix: [[0.0; 4]; 4],
            light_matrix: [[0.0; 4]; 4],
            eye: [0.0, 0.0, 1.0, 1.0],
            sun: [0.0, 0.0, 1.0, 0.0],
            settings: [0.0; 4],
            local_light_count: [0; 4],
            local_lights: Default::default(),
            fog: Default::default(),
            bloom: [0.0; 4],
            grade: Default::default(),
            ao: Default::default(),
            view_depth: [0.0, 0.0, -1.0, 8.0],
            height_fog: Default::default(),
            shadow_cascades: Default::default(),
            local_shadows: Default::default(),
            sky_matrix: [[0.0; 4]; 4],
            environment_irradiance: [[0.0; 4]; 9],
            grade_ranges: Default::default(),
            screen_edges: Default::default(),
        },
    });
    target.draw_rgba8(Frame {
        clear: [0.7, 0.6, 0.5, 1.0],
        vertices: &vertices,
        draws: &draws,
        material_details: &[],
        material_uvs: &[],
        lighting,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    })
}

fn pixel(data: &[u8], x: u32, y: u32) -> &[u8] {
    let start = ((y * SIZE.width + x) * 4) as usize;
    &data[start..start + 4]
}

#[test]
#[ignore = "requires native graphics adapters"]
fn ascii_preserves_full_resolution_hdr_hud() -> Result<()> {
    let backend = Backend::Wgpu;
    for aa in [AntiAliasing::Off, AntiAliasing::Fxaa, AntiAliasing::Msaa4x] {
        let options = Options {
            anti_aliasing: aa,
            validation: true,
            ..Default::default()
        };
        let mut plain = Offscreen::open(backend, SIZE, options, None)?;
        let baseline = panel(&mut plain)?;
        for source in [
            ascii::Source::Color,
            ascii::Source::Depth,
            ascii::Source::Contour,
        ] {
            let mut target = Offscreen::new_with_ascii_source(backend, SIZE, options, source)?;
            assert_eq!(target.anti_aliasing(), aa);
            let pixels = panel(&mut target)?;
            assert!((0..SIZE.width).any(|x| pixel(&pixels, x, 0) != pixel(&baseline, x, 0)));
            for y in 2..10 {
                for x in 3..22 {
                    assert_eq!(
                        pixel(&pixels, x, y),
                        pixel(&baseline, x, y),
                        "{source:?} {aa:?} at {x},{y}",
                    );
                }
            }
            println!("{source:?} {aa:?} preserved HDR HUD");
        }
    }
    Ok(())
}
