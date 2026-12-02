use anyhow::{Result, ensure};
use zeph_rhi::{AlphaMode, Draw, DrawTexture, Extent, Frame, TextureHandle, TextureUpload, Vertex};

use super::{Target, Workload};

const TILE: u32 = 4;
const PROBE: u32 = 1;

pub(super) fn extent(workload: &Workload) -> Extent {
    Extent {
        width: workload.count * TILE,
        height: workload.dimensions.len() as u32 * TILE,
    }
}

pub(super) fn verify(
    target: &mut Target,
    workload: &Workload,
    uploads: &[TextureUpload<'_>],
    textures: &[TextureHandle],
) -> Result<usize> {
    ensure!(
        textures.len() == uploads.len(),
        "texture upload returned the wrong number of handles"
    );
    let display = extent(workload);
    let levels = workload.dimensions.len();
    let mut vertices = Vec::with_capacity(textures.len() * levels * 6);
    let mut draws = Vec::with_capacity(textures.len() * levels);
    for (column, &texture) in textures.iter().enumerate() {
        for (level, &size) in workload.dimensions.iter().enumerate() {
            draws.push(Draw {
                first_vertex: vertices.len() as u32,
                vertex_count: 6,
                texture: Some(DrawTexture::Sprite(texture)),
                alpha: AlphaMode::Opaque,
            });
            vertices.extend(quad(
                display,
                column as u32,
                level as u32,
                workload.dimensions[0].width,
                size,
            ));
        }
    }
    let pixels = target.draw(Frame {
        clear: [0.0, 0.0, 0.0, 0.0],
        vertices: &vertices,
        material_details: &[],
        material_uvs: &[],
        draws: &draws,
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    })?;
    let pixels = pixels.as_chunks::<4>().0;
    ensure!(
        pixels.len() == (display.width * display.height) as usize,
        "texture probe output dimensions changed"
    );
    for (column, upload) in uploads.iter().enumerate() {
        for (level, (&size, mip)) in workload.dimensions.iter().zip(upload.mips).enumerate() {
            let x = column * TILE as usize + PROBE as usize;
            let y = level * TILE as usize + PROBE as usize;
            let actual = pixels[y * display.width as usize + x];
            let texel = (size.height / 2 * size.width + size.width / 2) as usize;
            let expected = mip.as_chunks::<4>().0[texel];
            ensure!(
                actual == expected,
                "texture {column} mip {level} probe changed {expected:?} to {actual:?}"
            );
        }
    }
    Ok(draws.len())
}

fn quad(display: Extent, column: u32, level: u32, width: u32, size: Extent) -> [Vertex; 6] {
    // Implicit nearest mip selection needs an exact power of two texels per screen pixel.
    let step = (1_u32 << level) as f32 / width as f32;
    let u = (size.width as f32 / 2.0).floor() / size.width as f32 + 0.5 / size.width as f32;
    let v = (size.height as f32 / 2.0).floor() / size.height as f32 + 0.5 / size.height as f32;
    let left_u = u - (PROBE as f32 + 0.5) * step;
    [[0, 0], [1, 0], [1, 1], [0, 0], [1, 1], [0, 1]].map(|[dx, dy]| {
        let x = (column + dx) * TILE;
        let y = (level + dy) * TILE;
        Vertex {
            clip_position: [
                2.0 * x as f32 / display.width as f32 - 1.0,
                1.0 - 2.0 * y as f32 / display.height as f32,
                0.5,
                1.0,
            ],
            uv: [left_u + (dx * TILE) as f32 * step, v],
            color: [1.0; 4],
            ..Default::default()
        }
    })
}
