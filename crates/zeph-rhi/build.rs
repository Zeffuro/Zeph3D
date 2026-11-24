use std::{env, f64::consts::TAU, fs, path::PathBuf};

use half::f16;

const SIZE: u32 = 64;
const SAMPLES: u32 = 1024;

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    let angles: Vec<_> = (0..SAMPLES)
        .map(|index| (TAU * f64::from(index) / f64::from(SAMPLES)).cos())
        .collect();
    let mut table = Vec::with_capacity((SIZE * SIZE * 8) as usize);
    for row in 0..SIZE {
        let roughness = f64::from(row) / f64::from(SIZE - 1);
        let alpha_sq = roughness.powi(4);
        let samples: Vec<_> = angles
            .iter()
            .enumerate()
            .map(|(index, azimuth)| {
                let xi = f64::from((index as u32).reverse_bits()) * (1.0 / 4294967296.0);
                let cos_theta = ((1.0 - xi) / (1.0 - xi * (1.0 - alpha_sq))).sqrt();
                (azimuth * (1.0 - cos_theta * cos_theta).sqrt(), cos_theta)
            })
            .collect();
        for column in 0..SIZE {
            let nv = (f64::from(column) / f64::from(SIZE - 1)).max(1e-4);
            let [scale, bias] = integrate(nv, alpha_sq, &samples);
            for value in [scale, bias, 0.0, 1.0] {
                table.extend(f16::from_f64(value).to_le_bytes());
            }
        }
    }
    let path = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo build directory"));
    fs::write(path.join("environment_brdf.rgba16"), table)
}

fn integrate(nv: f64, alpha_sq: f64, samples: &[(f64, f64)]) -> [f64; 2] {
    let view_x = (1.0 - nv * nv).sqrt();
    let root_v = (alpha_sq + (1.0 - alpha_sq) * nv * nv).sqrt();
    let mut scale = 0.0;
    let mut bias = 0.0;
    for &(hx, nh) in samples {
        let vh = view_x * hx + nv * nh;
        let nl = 2.0 * vh * nh - nv;
        if nl > 0.0 {
            let root_l = (alpha_sq + (1.0 - alpha_sq) * nl * nl).sqrt();
            // Correlated Smith G divided by N·V, with the remaining GGX sampling PDF terms.
            let weight = 2.0 * nl * vh / (nh * (root_v * nl + root_l * nv));
            let fresnel = (1.0 - vh.min(1.0)).powi(5);
            scale += (1.0 - fresnel) * weight;
            bias += fresnel * weight;
        }
    }
    let norm = (samples.len() as f64).max(scale + bias);
    [scale / norm, bias / norm]
}
