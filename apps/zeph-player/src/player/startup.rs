use zeph_rhi::{AlphaMode, Draw, DrawTexture, Extent, Frame, FrameStatus, Renderer, Vertex};

const WORDMARK: [[u8; 7]; 6] = [
    [31, 1, 2, 4, 8, 16, 31],
    [0, 0, 14, 17, 31, 16, 15],
    [0, 0, 30, 17, 30, 16, 16],
    [16, 16, 22, 25, 17, 17, 17],
    [30, 1, 1, 14, 1, 1, 30],
    [30, 17, 17, 17, 17, 17, 30],
];

pub(super) fn show(renderer: &mut dyn Renderer, extent: Extent) {
    if !extent.has_area() {
        return;
    }
    let width = extent.width as f32;
    let height = extent.height as f32;
    let scale = (width / 150.0).min(height / 48.0).floor().clamp(1.0, 11.0);
    let origin = [(width - 35.0 * scale) * 0.5, (height - 7.0 * scale) * 0.5];
    let mut vertices = Vec::with_capacity(720);
    for (letter, glyph) in WORDMARK.iter().enumerate() {
        for (row, bits) in glyph.iter().enumerate() {
            for column in 0..5 {
                if bits & (16 >> column) != 0 {
                    let x = origin[0] + (letter * 6 + column) as f32 * scale;
                    let y = origin[1] + row as f32 * scale;
                    for (dx, dy) in [
                        (0., 0.),
                        (0., scale),
                        (scale, 0.),
                        (scale, 0.),
                        (0., scale),
                        (scale, scale),
                    ] {
                        vertices.push(Vertex {
                            clip_position: [
                                2.0 * (x + dx) / width - 1.0,
                                1.0 - 2.0 * (y + dy) / height,
                                1.0,
                                1.0,
                            ],
                            color: [0.85, 0.91, 0.98, 1.0],
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }
    let draws = [Draw {
        first_vertex: 0,
        vertex_count: vertices.len() as u32,
        texture: Some(DrawTexture::ScreenOverlay(None)),
        alpha: AlphaMode::Opaque,
    }];
    let frame = Frame {
        clear: [0.02, 0.027, 0.043, 1.0],
        vertices: &vertices,
        material_details: &[],
        material_uvs: &[],
        draws: &draws,
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    match renderer.draw(frame) {
        Ok(FrameStatus::Presented { .. }) => println!("Presented Zeph3D loading screen"),
        Ok(_) => {}
        Err(error) => eprintln!("Could not present the Zeph3D loading screen: {error:#}"),
    }
}
