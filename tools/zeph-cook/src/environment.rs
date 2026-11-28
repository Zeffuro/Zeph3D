use std::{f32::consts as angle, f64::consts::PI, io::Cursor, path::Path};

use anyhow::{Context, Result, ensure};
use glam::{Vec2, Vec3};
use half::f16;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, Rgb, Rgb32FImage};
use zeph_asset::{AssetId, AssetKind, EnvironmentMap, MAX_ENVIRONMENT_WIDTH, encode, read_file};

const MAX_SOURCE_WIDTH: u32 = 4096;

pub fn cook(path: &Path, id: &AssetId) -> Result<Vec<u8>> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    let format = match extension.to_ascii_lowercase().as_str() {
        "hdr" => ImageFormat::Hdr,
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        _ => anyhow::bail!("Environment source must be a Radiance HDR, PNG or JPEG panorama"),
    };
    let bytes = read_file(path)?;
    let map = decode_source(&bytes, format)?;
    encode(
        id,
        AssetKind::Environment,
        EnvironmentMap::SCHEMA_VERSION,
        &[crate::source_dependency(id, &bytes)?],
        &map.payload(),
    )
}

fn decode_source(bytes: &[u8], format: ImageFormat) -> Result<EnvironmentMap> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_WIDTH);
    limits.max_image_height = Some(MAX_SOURCE_WIDTH / 2);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .context("read environment image header")?;
    let (width, height) = decoder.dimensions();
    ensure!(
        width <= MAX_SOURCE_WIDTH && height > 0 && height.checked_mul(2) == Some(width),
        "expected a 2:1 equirectangular image up to {MAX_SOURCE_WIDTH} pixels wide"
    );
    let mut source = DynamicImage::from_decoder(decoder)
        .context("decode environment image pixels")?
        .into_rgb32f();
    if format != ImageFormat::Hdr {
        for pixel in source.pixels_mut() {
            for channel in &mut pixel.0 {
                *channel = if *channel <= 0.04045 {
                    *channel / 12.92
                } else {
                    ((*channel + 0.055) / 1.055).powf(2.4)
                };
            }
        }
    }
    ensure!(
        source
            .as_raw()
            .iter()
            .all(|&channel| (0.0..=f16::MAX.to_f32()).contains(&channel)),
        "HDR radiance must be finite and between 0 and 65504"
    );
    let base_width = (1 << width.ilog2()).min(MAX_ENVIRONMENT_WIDTH);
    let base_height = base_width / 2;
    let base = if source.dimensions() == (base_width, base_height) {
        source
    } else {
        reduce(&source, base_width, base_height)
    };
    bake(base)
}

fn bake(base: Rgb32FImage) -> Result<EnvironmentMap> {
    let width = base.width();
    let last_level = width.ilog2();
    let roughness_levels = last_level.saturating_sub(4).max(1);
    let irradiance = diffuse_irradiance(&base);
    let mut mips = vec![encode_mip(&base)];
    let source = RadiancePyramid::new(base);
    let filter = |level: u32| {
        let roughness = level as f32 / roughness_levels as f32;
        source.prefilter(width >> level, roughness, (128_u32 << level).min(1024))
    };
    for level in 1..roughness_levels {
        mips.push(encode_mip(&filter(level)));
    }
    let mut image = filter(roughness_levels);
    mips.push(encode_mip(&image));
    for level in roughness_levels + 1..=last_level {
        let width = width >> level;
        image = reduce(&image, width, (width / 2).max(1));
        mips.push(encode_mip(&image));
    }
    EnvironmentMap::from_filtered_mips(width, mips, irradiance)
}

fn encode_mip(image: &Rgb32FImage) -> Vec<u8> {
    image
        .pixels()
        .flat_map(|pixel| {
            [pixel.0[0], pixel.0[1], pixel.0[2], 1.0]
                .into_iter()
                .flat_map(|channel| f16::from_f32(channel).to_le_bytes())
        })
        .collect()
}

fn edge_integrals<const N: usize>(
    size: u32,
    start: f64,
    span: f64,
    primitive: impl Fn(f64) -> [f64; N],
) -> Vec<[f64; N]> {
    let edges: Vec<_> = (0..=size)
        .map(|edge| primitive(start + span * f64::from(edge) / f64::from(size)))
        .collect();
    edges
        .windows(2)
        .map(|pair| std::array::from_fn(|i| pair[1][i] - pair[0][i]))
        .collect()
}

fn diffuse_irradiance(source: &Rgb32FImage) -> [[f32; 3]; 9] {
    // Integrate each basis polynomial over the texel's spherical cell.
    let latitudes = edge_integrals(source.height(), 0.0, PI, |theta| {
        let (sin, cos) = libm::sincos(theta);
        let cos_cubed = cos * cos * cos;
        [
            -cos,
            (theta - sin * cos) / 2.0,
            sin * sin / 2.0,
            sin * sin * sin / 3.0,
            -cos + cos_cubed / 3.0,
            cos - cos_cubed,
        ]
    });
    let longitudes = edge_integrals(source.width(), -PI, 2.0 * PI, |phi| {
        let (sin, cos) = libm::sincos(phi);
        [phi, sin, -cos, sin * sin / 2.0, sin * cos]
    });
    let mut moments = [[0.0; 3]; 9];
    let baseline = source.get_pixel(0, 0).0.map(f64::from);
    for (x, y, pixel) in source.enumerate_pixels() {
        let [area, radial, up, radial_up, radial_squared, up_squared] = latitudes[y as usize];
        let [arc, cos, sin, cos_sin, cos_squared_minus_sin_squared] = longitudes[x as usize];
        let weights = [
            area * arc,
            radial * cos,
            up * arc,
            radial * sin,
            radial_up * cos,
            radial_up * sin,
            radial_squared * cos_sin,
            up_squared * arc,
            radial_squared * cos_squared_minus_sin_squared,
        ];
        let rgb: [f64; 3] =
            std::array::from_fn(|channel| f64::from(pixel.0[channel]) - baseline[channel]);
        for (moment, weight) in moments.iter_mut().zip(weights) {
            for (sum, radiance) in moment.iter_mut().zip(rgb) {
                *sum += weight * radiance;
            }
        }
    }
    // Divide by each basis norm and apply the Lambertian band gains (1, 2/3, 1/4).
    let gains = [
        0.25,
        0.5,
        0.5,
        0.5,
        15.0 / 16.0,
        15.0 / 16.0,
        15.0 / 16.0,
        5.0 / 64.0,
        15.0 / 64.0,
    ];
    moments[0]
        .iter_mut()
        .zip(baseline)
        .for_each(|(sum, value)| *sum += 4.0 * PI * value);
    std::array::from_fn(|i| moments[i].map(|value| (value * (gains[i] / PI)) as f32))
}

struct RadianceMip {
    image: Rgb32FImage,
    log_areas: Vec<f32>,
}

struct RadiancePyramid {
    mips: Vec<RadianceMip>,
    base_height: u32,
}

impl RadiancePyramid {
    fn new(base: Rgb32FImage) -> Self {
        let base_height = base.height();
        let mut mips = vec![RadianceMip {
            log_areas: row_log_areas(base.width(), base_height, base_height),
            image: base,
        }];
        while let Some(previous) = mips.last()
            && previous.image.width() > 1
        {
            let width = previous.image.width() / 2;
            let height = (width / 2).max(1);
            mips.push(RadianceMip {
                image: reduce(&previous.image, width, height),
                log_areas: row_log_areas(width, height, base_height),
            });
        }
        Self { mips, base_height }
    }

    fn sample(&self, uv: Vec2, log_solid_angle: f32) -> Vec3 {
        let row = ((uv.y * self.base_height as f32) as usize).min(self.base_height as usize - 1);
        let upper = self
            .mips
            .partition_point(|mip| mip.log_areas[row] < log_solid_angle);
        if upper == 0 {
            return bilinear(&self.mips[0].image, uv);
        }
        if upper == self.mips.len() {
            return bilinear(&self.mips[upper - 1].image, uv);
        }
        let lo = &self.mips[upper - 1];
        let hi = &self.mips[upper];
        let blend = (log_solid_angle - lo.log_areas[row]) / (hi.log_areas[row] - lo.log_areas[row]);
        bilinear(&lo.image, uv).lerp(bilinear(&hi.image, uv), blend)
    }

    fn prefilter(&self, width: u32, roughness: f32, sample_count: u32) -> Rgb32FImage {
        if width == 1 {
            return self.mips.last().unwrap().image.clone();
        }
        let height = width / 2;
        let samples = ggx_samples(roughness, sample_count);
        Rgb32FImage::from_fn(width, height, |x, y| {
            let (normal, tangent, bitangent) = texel_frame(x, y, width, height);
            let mut radiance = Vec3::ZERO;
            for sample in &samples {
                let [x, y, z] = sample.direction.to_array();
                let direction = normal * z + tangent * x + bitangent * y;
                let uv = Vec2::new(
                    0.5 + libm::atan2f(direction.z, direction.x) / angle::TAU,
                    libm::acosf(direction.y.clamp(-1.0, 1.0)) / angle::PI,
                );
                radiance += self.sample(uv, sample.log_solid_angle) * sample.weight;
            }
            Rgb(radiance.to_array())
        })
    }
}

fn row_log_areas(width: u32, height: u32, base_height: u32) -> Vec<f32> {
    let longitude = 2.0 * PI / f64::from(width);
    let rows = edge_integrals(height, 0.0, PI, |theta| [-libm::cos(theta)]);
    (0..base_height)
        .map(|row| {
            let v = (row as f32 + 0.5) / base_height as f32;
            let (a, blend) = texel_axis(v, height);
            let area = |y: i32| rows[y.clamp(0, height as i32 - 1) as usize][0];
            let solid_angle = longitude * (area(a) + f64::from(blend) * (area(a + 1) - area(a)));
            libm::log2(solid_angle) as f32
        })
        .collect()
}

fn texel_axis(uv: f32, size: u32) -> (i32, f32) {
    let texel = uv * size as f32 - 0.5;
    let left = texel.floor();
    (left as i32, texel - left)
}

fn bilinear(image: &Rgb32FImage, uv: Vec2) -> Vec3 {
    let (width, height) = image.dimensions();
    let (left, tx) = texel_axis(uv.x, width);
    let (top, ty) = texel_axis(uv.y, height);
    let row = |y: i32| {
        let y = y.clamp(0, height as i32 - 1) as u32;
        let read =
            |x: i32| Vec3::from_array(image.get_pixel(x.rem_euclid(width as i32) as u32, y).0);
        read(left).lerp(read(left + 1), tx)
    };
    row(top).lerp(row(top + 1), ty)
}

fn texel_frame(x: u32, y: u32, width: u32, height: u32) -> (Vec3, Vec3, Vec3) {
    let phi = angle::TAU * ((x as f32 + 0.5) / width as f32 - 0.5);
    let theta = angle::PI * (y as f32 + 0.5) / height as f32;
    let (sin_phi, cos_phi) = libm::sincosf(phi);
    let (sin_theta, cos_theta) = libm::sincosf(theta);
    let normal = Vec3::new(sin_theta * cos_phi, cos_theta, sin_theta * sin_phi);
    let tangent = Vec3::new(-sin_phi, 0.0, cos_phi);
    (normal, tangent, normal.cross(tangent))
}

struct GgxSample {
    direction: Vec3,
    log_solid_angle: f32,
    weight: f32,
}

fn ggx_samples(roughness: f32, count: u32) -> Vec<GgxSample> {
    let alpha = roughness * roughness;
    let alpha_squared = alpha * alpha;
    let mut samples = Vec::with_capacity(count as usize);
    for i in 0..count / 2 {
        let xi = i.reverse_bits() as f32 / 4_294_967_296.0;
        let denominator = 1.0 - xi + alpha_squared * xi;
        let cos_half_squared = (1.0 - xi) / denominator;
        let cos_light = 2.0 * cos_half_squared - 1.0;
        if cos_light <= 0.0 {
            continue;
        }
        let sin_light = 2.0 * (alpha_squared * xi * (1.0 - xi)).sqrt() / denominator;
        let (sin, cos) = libm::sincosf(angle::TAU * i as f32 / count as f32);
        let x = cos * sin_light;
        let y = sin * sin_light;
        // With N = V, reflection has PDF D/4. Sample the source over its reciprocal footprint.
        let solid_angle =
            4.0 * angle::PI * alpha_squared / (count as f32 * (denominator * denominator));
        let log_solid_angle = libm::log2f(solid_angle);
        for (x, y) in [(x, y), (-x, -y)] {
            samples.push(GgxSample {
                direction: Vec3::new(x, y, cos_light),
                log_solid_angle,
                weight: cos_light,
            });
        }
    }
    let weight_sum: f32 = samples.iter().map(|sample| sample.weight).sum();
    for sample in &mut samples {
        sample.weight /= weight_sum;
    }
    samples
}

fn reduce(source: &Rgb32FImage, width: u32, height: u32) -> Rgb32FImage {
    let (source_width, source_height) = source.dimensions();
    // Area in longitude is linear. Area between latitudes is the difference of cosines.
    let latitudes: Vec<_> = (0..=source_height * height)
        .map(|edge| libm::cos(PI * f64::from(edge) / f64::from(source_height * height)))
        .collect();
    Rgb32FImage::from_fn(width, height, |x, y| {
        let (left, right) = (x * source_width, (x + 1) * source_width);
        let (top, bottom) = (y * source_height, (y + 1) * source_height);
        let mut sum = [0.0; 3];
        for sy in top / height..bottom.div_ceil(height) {
            let top = top.max(sy * height) as usize;
            let bottom = bottom.min((sy + 1) * height) as usize;
            let latitude = latitudes[top] - latitudes[bottom];
            for sx in left / width..right.div_ceil(width) {
                let longitude = right.min((sx + 1) * width) - left.max(sx * width);
                let weight = latitude * f64::from(longitude);
                for (total, sample) in sum.iter_mut().zip(source.get_pixel(sx, sy).0) {
                    *total += weight * f64::from(sample);
                }
            }
        }
        let area = f64::from(right - left) * (latitudes[top as usize] - latitudes[bottom as usize]);
        Rgb(sum.map(|value| (value / area) as f32))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mip_pixel(map: &EnvironmentMap, level: usize, pixel: usize) -> [f32; 3] {
        std::array::from_fn(|channel| {
            let start = pixel * 8 + 2 * channel;
            f16::from_le_bytes(map.mips()[level][start..start + 2].try_into().unwrap()).to_f32()
        })
    }

    #[test]
    fn preserves_bright_and_dim_rgb_at_the_correct_latitude() -> Result<()> {
        let mut hdr = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 4\n".to_vec();
        hdr.extend([128, 64, 32, 134].repeat(4));
        hdr.extend([128, 32, 64, 121].repeat(4));
        let map = decode_source(&hdr, ImageFormat::Hdr)?;
        assert_eq!(map.dimensions(), [4, 2]);
        assert_eq!(mip_pixel(&map, 0, 0), [32.0, 16.0, 8.0]);
        assert_eq!(
            mip_pixel(&map, 0, 4),
            [0.00390625, 0.0009765625, 0.001953125]
        );
        assert_eq!(mip_pixel(&map, 2, 0), [16.0, 8.0, 4.0]);
        assert!(decode_source(&hdr[..hdr.len() - 1], ImageFormat::Hdr).is_err());
        Ok(())
    }

    #[test]
    fn image_panorama_cooks_srgb_pixels_to_linear_radiance() -> Result<()> {
        for format in [ImageFormat::Png, ImageFormat::Jpeg] {
            let image = image::RgbImage::from_fn(16, 8, |_, _| Rgb([128, 128, 128]));
            let mut bytes = Cursor::new(Vec::new());
            image.write_to(&mut bytes, format)?;
            let map = decode_source(bytes.get_ref(), format)?;
            assert_eq!(map.dimensions(), [16, 8]);
            for channel in mip_pixel(&map, 0, 0) {
                assert!((channel - 0.21586).abs() < 0.004);
            }
        }
        let image = image::RgbImage::new(4, 4);
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, ImageFormat::Png)?;
        assert!(decode_source(bytes.get_ref(), ImageFormat::Png).is_err());
        Ok(())
    }

    #[test]
    fn includes_odd_edges_and_smaller_polar_texels() {
        let source = Rgb32FImage::from_fn(6, 3, |x, y| {
            Rgb([
                if x == 5 { 6.0 } else { 0.0 },
                if y == 0 { 4.0 } else { 0.0 },
                3.0,
            ])
        });
        let smaller = reduce(&source, 4, 2);
        assert_eq!(reduce(&smaller, 1, 1).get_pixel(0, 0).0, [1.0, 1.0, 3.0]);
    }

    #[test]
    fn integrates_constant_radiance_at_small_extents() -> Result<()> {
        let radiance = [0.125, 3.0, 65504.0];
        let mut expected = [[0.0; 3]; 9];
        expected[0] = radiance;
        for width in [2, 4, 32] {
            let map = bake(Rgb32FImage::from_pixel(width, width / 2, Rgb(radiance)))?;
            assert_eq!(map.irradiance(), Some(&expected));
            for (level, mip) in map.mips().iter().enumerate() {
                for pixel in 0..mip.len() / 8 {
                    assert_eq!(mip_pixel(&map, level, pixel), radiance);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn projects_directional_radiance_in_shader_order() {
        let base = Vec3::new(1.0, 2.0, 3.0);
        let linear = |[x, y, z]: [f32; 3]| Vec3::new(0.25 * x, 0.4 * y, 0.6 * z);
        let quadratic = |[x, y, z]: [f32; 3]| {
            Vec3::new(
                0.25 * y * z,
                0.25 * x * z + 0.5 * (3.0 * y * y - 1.0),
                -0.8 * x * y + 0.75 * (x * x - z * z),
            )
        };
        let source = Rgb32FImage::from_fn(128, 64, |x, y| {
            let direction = texel_frame(x, y, 128, 64).0.to_array();
            Rgb((base + linear(direction) + quadratic(direction)).to_array())
        });
        let coefficients = diffuse_irradiance(&source).map(Vec3::from_array);
        for normal in [
            Vec3::X,
            Vec3::Y,
            -Vec3::Y,
            Vec3::NEG_Z,
            Vec3::new(0.28, 0.53, 0.8).normalize(),
            Vec3::new(0.42, -0.45, 0.8).normalize(),
        ] {
            let [x, y, z] = normal.to_array();
            let basis = [
                1.0,
                x,
                y,
                z,
                x * y,
                y * z,
                x * z,
                3.0 * y * y - 1.0,
                x * x - z * z,
            ];
            let actual: Vec3 = coefficients
                .iter()
                .zip(basis)
                .map(|(&coefficient, basis)| coefficient * basis)
                .sum();
            let expected = base
                + linear(normal.to_array()) * (2.0 / 3.0)
                + quadratic(normal.to_array()) * 0.25;
            assert!(
                (actual - expected).abs().max_element() < 0.001,
                "{normal}: {actual} vs {expected}"
            );
        }
    }

    #[test]
    fn prefilters_a_seam_crossing_highlight_against_ggx_quadrature() -> Result<()> {
        let source = Rgb32FImage::from_fn(128, 64, |x, y| {
            let direction = texel_frame(x, y, 128, 64).0;
            Rgb([1.0 + 16.0 * (-direction.x).max(0.0).powi(24), 0.5, 2.0])
        });
        let map = bake(source.clone())?;
        assert_eq!(map.mips()[0], encode_mip(&source));
        let mut peak = [0.0; 3];
        let mut shoulder = [0.0; 3];
        for level in 1..=3 {
            let width = 128 >> level;
            let height = width / 2;
            let roughness = level as f32 / 3.0;
            let y = height / 2 - 1;
            for x in [0, width - 1, width / 8, width / 2] {
                let normal = texel_frame(x, y, width, height).0;
                let expected = ggx_reference(&source, normal, roughness);
                let actual = mip_pixel(&map, level, (y * width + x) as usize)[0];
                assert!(
                    (actual - expected).abs() < 0.06 + 0.04 * expected,
                    "mip {level} ({x}, {y}): {actual} vs {expected}",
                );
                if x == 0 {
                    peak[level - 1] = actual;
                }
                if x == width / 8 {
                    shoulder[level - 1] = actual;
                }
            }
        }
        assert!(peak[0] > peak[1] && peak[1] > peak[2]);
        assert!(shoulder[2] > shoulder[0] + 0.25);
        Ok(())
    }

    fn ggx_reference(source: &Rgb32FImage, normal: Vec3, roughness: f32) -> f32 {
        let (width, height) = source.dimensions();
        let alpha_sq = f64::from(roughness).powi(4);
        let dtheta = PI / f64::from(height);
        let mut weighted = 0.0;
        let mut total_weight = 0.0;
        for (x, y, pixel) in source.enumerate_pixels() {
            let direction = texel_frame(x, y, width, height).0;
            let cosine = f64::from(direction.dot(normal).clamp(0.0, 1.0));
            let cos_half_sq = (1.0 + cosine) / 2.0;
            let density = alpha_sq / (1.0 + (alpha_sq - 1.0) * cos_half_sq).powi(2);
            let row = f64::from(y) * dtheta;
            let weight = density * cosine * (row.cos() - (row + dtheta).cos());
            weighted += weight * f64::from(pixel.0[0]);
            total_weight += weight;
        }
        (weighted / total_weight) as f32
    }
}
