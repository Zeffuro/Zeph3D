use std::ops::Range;

use glam::{DVec2, DVec3, Mat4, Vec3};
use zeph_asset::AssetId;
use zeph_rhi::{Extent, VisibilityMaterialVertex};

type Role<'a> = (usize, &'a AssetId, [u32; 2], u16);
const TEXEL_REFERENCE: f64 = 2048.0;

pub(super) struct DrawFootprint {
    pub(super) center: Vec3,
    pub(super) half: f32,
    pub(super) vertices: Range<usize>,
    roles: Vec<(AssetId, f32)>,
}

impl DrawFootprint {
    pub(super) fn build<'a>(
        indices: &[u32],
        read: &mut impl FnMut(usize) -> &'a VisibilityMaterialVertex,
        roles: &[Role<'_>],
        samples: &mut Vec<(f64, f64)>,
        position: impl Fn([f32; 3]) -> [f32; 3],
    ) -> Option<Self> {
        if roles.is_empty() || indices.is_empty() {
            return None;
        }
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let mut first = usize::MAX;
        let mut end = 0;
        for &index in indices {
            let index = index as usize;
            let position = Vec3::from_array(position(read(index).position));
            min = min.min(position);
            max = max.max(position);
            first = first.min(index);
            end = end.max(index + 1);
        }
        let half = ((max - min) * 0.5).max_element();
        let measured = roles
            .iter()
            .filter_map(|&(role, id, size, anisotropy)| {
                samples.clear();
                let channels = DVec2::new(f64::from(size[0]), f64::from(size[1])) / TEXEL_REFERENCE;
                for triangle in indices.as_chunks::<3>().0 {
                    let vertices = [
                        read(triangle[0] as usize),
                        read(triangle[1] as usize),
                        read(triangle[2] as usize),
                    ];
                    let positions =
                        vertices.map(|v| Vec3::from_array(position(v.position)).as_dvec3());
                    let uvs = vertices.map(|v| uv(v, role) * channels);
                    if let Some(sample) = triangle_footprint(positions, uvs, f64::from(anisotropy))
                    {
                        samples.push(sample);
                    }
                }
                weighted_span(samples, f64::from(2.0 * half)).map(|span| (id.clone(), span as f32))
            })
            .collect::<Vec<_>>();
        (!measured.is_empty()).then_some(Self {
            center: (min + max) * 0.5,
            half,
            vertices: first..end,
            roles: measured,
        })
    }

    pub(super) fn observe(
        &self,
        clip: Mat4,
        center: Vec3,
        instance_half: f32,
        extent: Extent,
        observe: &mut impl FnMut(&AssetId, f32),
    ) {
        let projection = clip * Mat4::from_translation(center);
        let scale = super::super::super::mesh_lod::projected_scale(projection, Vec3::ZERO, extent);
        let screen_size = extent.width.max(extent.height) as f32;
        let limit = screen_size / (2.0 * self.half);
        let pixels_per_unit = scale.map_or(limit, |scale| (scale * instance_half).min(limit));
        for (id, span) in &self.roles {
            let span = if span.is_finite() {
                *span
            } else {
                2.0 * self.half
            };
            let pixels = pixels_per_unit * span;
            observe(
                id,
                if pixels.is_finite() {
                    pixels
                } else {
                    screen_size
                },
            );
        }
    }
}

fn uv(vertex: &VisibilityMaterialVertex, role: usize) -> DVec2 {
    let [mx, my, nx, ny] = vertex.metal_normal_uv;
    let [ox, oy, ex, ey] = vertex.occlusion_emissive_uv;
    let [x, y] = match role {
        0 => vertex.uv,
        1 => [mx, my],
        2 => [nx, ny],
        3 => [ox, oy],
        4 => [ex, ey],
        _ => unreachable!("unknown material texture role"),
    };
    DVec2::new(f64::from(x), f64::from(y))
}

fn triangle_footprint(
    [a, b, c]: [DVec3; 3],
    [ta, tb, tc]: [DVec2; 3],
    anisotropy: f64,
) -> Option<(f64, f64)> {
    let edge = b - a;
    let other = c - a;
    let length = edge.length();
    let area = edge.cross(other).length();
    if area == 0.0 || !area.is_finite() {
        return None;
    }
    let along = (tb - ta) / length;
    let across = ((tc - ta) - along * (edge.dot(other) / length)) / (area / length);
    // The UV Jacobian's singular values bound the sampler footprint even if a UV axis is constant.
    let x = along.length_squared();
    let y = across.length_squared();
    let major = ((x + y + (x - y).hypot(2.0 * along.dot(across))) * 0.5).sqrt();
    if major == 0.0 {
        return Some((f64::INFINITY, area));
    }
    let minor = along.perp_dot(across).abs() / major;
    let scale = minor.max(major / anisotropy).recip();
    scale.is_finite().then_some((scale, area))
}

fn area_percentile(samples: &mut [(f64, f64)]) -> Option<f64> {
    samples.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let threshold = samples.iter().map(|sample| sample.1).sum::<f64>() * 0.95;
    let mut area = 0.0;
    samples.iter().find_map(|&(span, weight)| {
        area += weight;
        (area >= threshold).then_some(span)
    })
}

fn weighted_span(samples: &mut [(f64, f64)], bounds: f64) -> Option<f64> {
    let total = samples.iter().map(|sample| sample.1).sum::<f64>();
    if total == 0.0 {
        return None;
    }
    let mut finite_end = 0;
    let mut constant = 0.0;
    for index in 0..samples.len() {
        if samples[index].0.is_finite() {
            samples.swap(index, finite_end);
            finite_end += 1;
        } else {
            constant += samples[index].1;
        }
    }
    let span = area_percentile(&mut samples[..finite_end]).unwrap_or(0.0);
    Some(if constant >= total * 0.05 {
        span.max(bounds)
    } else {
        span
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mip_footprint_tracks_uv_density_and_effective_anisotropy() {
        let positions = [DVec3::ZERO, DVec3::X, DVec3::Y];
        let sparse = [DVec2::ZERO, DVec2::X, 0.125 * DVec2::Y];
        let dense = [DVec2::ZERO, 8.0 * DVec2::X, DVec2::Y];
        assert_eq!(triangle_footprint(positions, sparse, 1.0).unwrap().0, 1.0);
        assert_eq!(triangle_footprint(positions, dense, 1.0).unwrap().0, 0.125);
        assert_eq!(
            triangle_footprint(positions, sparse.map(|uv| uv * 2.0), 1.0)
                .unwrap()
                .0,
            0.5
        );
        assert_eq!(triangle_footprint(positions, sparse, 8.0).unwrap().0, 8.0);
        let line = [DVec2::ZERO, DVec2::X, DVec2::ZERO];
        assert_eq!(triangle_footprint(positions, line, 8.0).unwrap().0, 8.0);
        assert!(
            triangle_footprint(positions, [DVec2::ZERO; 3], 1.0)
                .unwrap()
                .0
                .is_infinite()
        );
        assert!(triangle_footprint([DVec3::ZERO; 3], line, 8.0).is_none());
    }

    #[test]
    fn mip_footprint_ignores_tiny_uv_outliers_and_uses_each_role() {
        let mut samples = [(f64::INFINITY, 0.04), (2.0, 0.44), (1.0, 0.52)];
        assert_eq!(weighted_span(&mut samples, 4.0), Some(2.0));
        let mut mixed = [(5.0, 0.90), (f64::INFINITY, 0.10)];
        assert_eq!(weighted_span(&mut mixed, 2.0), Some(5.0));
        let mut constant = [(f64::INFINITY, 1.0)];
        assert_eq!(weighted_span(&mut constant, 2.0), Some(2.0));
        let vertex = VisibilityMaterialVertex {
            uv: [1.0, 2.0],
            metal_normal_uv: [3.0, 4.0, 5.0, 6.0],
            occlusion_emissive_uv: [7.0, 8.0, 9.0, 10.0],
            ..Default::default()
        };
        for role in 0..5 {
            assert_eq!(
                uv(&vertex, role),
                DVec2::new((2 * role + 1) as f64, (2 * role + 2) as f64)
            );
        }
    }

    #[test]
    fn mip_footprint_has_a_finite_viewport_limit_across_the_camera_plane() -> anyhow::Result<()> {
        let footprint = DrawFootprint {
            center: Vec3::ZERO,
            half: 0.5,
            vertices: 0..3,
            roles: vec![(AssetId::parse("texture/example")?, 2.0)],
        };
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let clip = Mat4::perspective_rh(1.0, 1.6, 0.1, 128.0);
        for position in [Vec3::new(0.0, 0.0, -0.0001), Vec3::new(0.0, 0.0, 0.0001)] {
            let mut measured = None;
            footprint.observe(clip, position, 1.0, extent, &mut |_, pixels| {
                measured = Some(pixels)
            });
            assert_eq!(measured, Some(1920.0));
        }
        Ok(())
    }
}
