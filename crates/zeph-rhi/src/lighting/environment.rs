use std::f32::consts::{PI, TAU};

pub const ENVIRONMENT_WIDTH: u32 = 128;
pub const ENVIRONMENT_HEIGHT: u32 = 64;
pub const ENVIRONMENT_LEVELS: u32 = 6;
pub const ENVIRONMENT_LAYERS: u32 = 2;
pub const ENVIRONMENT_BRDF_SIZE: u32 = 64;

const RADIANCE_RANGE: f32 = 8.0;

/// RGBA16F lookup table with GGX Fresnel scale and bias in R and G.
pub fn environment_brdf_bytes() -> &'static [u8] {
    const BYTES: usize = (ENVIRONMENT_BRDF_SIZE * ENVIRONMENT_BRDF_SIZE * 8) as usize;
    const TABLE: &[u8; BYTES] =
        include_bytes!(concat!(env!("OUT_DIR"), "/environment_brdf.rgba16"));
    TABLE
}

/// Linear radiance divided by eight. Small resolution probes keep both
/// backends on filterable baseline formats while retaining bright emitters.
pub fn environment_bytes(layer: u32, level: u32) -> Vec<u8> {
    assert!(level < ENVIRONMENT_LEVELS && layer < ENVIRONMENT_LAYERS);
    let width = ENVIRONMENT_WIDTH >> level;
    let height = ENVIRONMENT_HEIGHT >> level;
    let blur = level as f32 / (ENVIRONMENT_LEVELS - 1) as f32;
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let theta = PI * (y as f32 + 0.5) / height as f32;
        let (sin_theta, cos_theta) = theta.sin_cos();
        for x in 0..width {
            let phi = TAU * ((x as f32 + 0.5) / width as f32 - 0.5);
            let (sin_phi, cos_phi) = phi.sin_cos();
            let direction = [sin_theta * cos_phi, cos_theta, sin_theta * sin_phi];
            let rgb = radiance(layer, direction, blur);
            pixels.extend(
                rgb.map(|value| ((value / RADIANCE_RANGE).clamp(0.0, 1.0) * 255.0).round() as u8),
            );
            pixels.push(255);
        }
    }
    pixels
}

fn radiance(layer: u32, direction: [f32; 3], blur: f32) -> [f32; 3] {
    let dome = (direction[1] * (1.0 - 0.55 * blur) * 0.5 + 0.5).clamp(0.0, 1.0);
    let lobe = |axis: [f32; 3], sharpness: f32| {
        let dot = direction.iter().zip(axis).map(|(a, b)| a * b).sum::<f32>();
        let power = sharpness / (1.0 + 1.2 * sharpness * blur * blur);
        dot.max(0.0).powf(power) * ((power + 1.0) / (sharpness + 1.0))
    };
    let (base, main, fill, a, b) = if layer == 0 {
        (
            [0.26, 0.12, 0.065],
            [6.8, 4.2, 1.85],
            [0.36, 1.34, 3.40],
            lobe([-0.54, 0.57, 0.62], 17.0),
            lobe([0.85, 0.27, -0.45], 11.0),
        )
    } else {
        (
            [0.065, 0.18, 0.39],
            [1.50, 3.70, 7.30],
            [2.4, 0.78, 0.26],
            lobe([0.48, 0.78, 0.40], 12.0),
            lobe([-0.73, 0.23, -0.64], 9.0),
        )
    };
    std::array::from_fn(|i| base[i] * (0.25 + 0.75 * dome) + main[i] * a + fill[i] * b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_have_different_colors_and_brighter_detail_at_sharp_mips() {
        for level in 0..ENVIRONMENT_LEVELS {
            let warm = environment_bytes(0, level);
            let cool = environment_bytes(1, level);
            assert_eq!(
                warm.len(),
                (ENVIRONMENT_WIDTH >> level) as usize * (ENVIRONMENT_HEIGHT >> level) as usize * 4
            );
            assert_ne!(warm, cool);
        }
        let diffuse = environment_bytes(0, ENVIRONMENT_LEVELS - 1);
        let sharp = environment_bytes(0, 0);
        assert!(sharp.iter().step_by(4).max() > diffuse.iter().step_by(4).max());
    }

    #[test]
    fn brdf_lookup_preserves_mirror_energy_and_rough_normal_incidence_response() {
        let size = ENVIRONMENT_BRDF_SIZE as usize;
        let texel = |x, y| {
            let offset = (y * size + x) * 8;
            let bytes: &[u8] = &environment_brdf_bytes()[offset..offset + 8];
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<Vec<_>>()
        };
        assert_eq!(texel(size - 1, 0), [0x3c00, 0, 0, 0x3c00]);
        let rough = texel(size - 1, size - 1);
        assert!((0x34d9..=0x34f6).contains(&rough[0]), "{rough:?}");
        assert!((1..0x0c00).contains(&rough[1]), "{rough:?}");
        assert_eq!(rough[2..], [0, 0x3c00]);
    }
}
