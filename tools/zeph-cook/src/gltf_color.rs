use anyhow::{Result, ensure};

pub(crate) fn clamp_vertex_color(color: [f32; 4]) -> Result<[f32; 4]> {
    // Tolerate small exporter rounding errors before using COLOR_0 as a multiplier.
    const TOLERANCE: f32 = 0.00025;
    ensure!(
        color
            .iter()
            .all(|value| (-TOLERANCE..=1.0 + TOLERANCE).contains(value)),
        "glTF vertex color outside 0..=1"
    );
    Ok(color.map(|value| value.clamp(0.0, 1.0)))
}
