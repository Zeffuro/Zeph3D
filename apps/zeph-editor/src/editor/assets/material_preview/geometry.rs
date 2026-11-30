use anyhow::Result;
use eframe::egui::{Color32, ColorImage};
use glam::{DVec2, DVec3};
use zeph_asset::Mesh;

use super::JobProgress;

const SIZE: usize = 144;
const SAMPLE_SIZE: usize = SIZE * 2;
const PADDING: f64 = 12.0;
const MAX_TRIANGLES: usize = 200_000;
const MAX_CANDIDATE_SAMPLES: usize = 12_000_000;
const LIGHT: DVec3 = DVec3::new(-0.36, -0.48, 0.80);

pub(super) fn draw(mesh: &Mesh, progress: &JobProgress) -> Result<Option<ColorImage>> {
    progress.check()?;
    let triangle_count = mesh
        .primitives()
        .iter()
        .map(|primitive| primitive.indices.len() / 3)
        .sum::<usize>();
    if triangle_count > MAX_TRIANGLES {
        return Ok(None);
    }

    let mut indexed = triangles(mesh);
    let Some(first) = indexed.next() else {
        return Ok(None);
    };
    let origin = position(first[0]);
    let toward_camera = DVec3::new(3.0, 2.2, 4.0).normalize();
    let right = DVec3::Y.cross(toward_camera).normalize();
    let down = right.cross(toward_camera);
    let project = |point| {
        let point = position(point) - origin;
        DVec3::new(point.dot(right), point.dot(down), point.dot(toward_camera))
    };

    let mut min = DVec2::splat(f64::INFINITY);
    let mut max = DVec2::splat(f64::NEG_INFINITY);
    for (index, triangle) in std::iter::once(first).chain(indexed).enumerate() {
        if index.is_multiple_of(256) {
            progress.check()?;
        }
        for point in triangle.map(project) {
            min = min.min(point.truncate());
            max = max.max(point.truncate());
        }
    }
    let extent = (max - min).max_element();
    if !extent.is_finite() || extent <= 0.0 {
        return Ok(None);
    }
    let scale = (SAMPLE_SIZE as f64 - 2.0 * PADDING) / extent;
    let center = (min + max) * 0.5;

    let mut raster = Rasterizer::new();
    for triangle in triangles(mesh) {
        progress.check()?;
        if !raster.draw(triangle.map(project), center, scale) {
            return Ok(None);
        }
    }
    progress.check()?;
    Ok(raster.finish())
}

fn position(point: [f32; 3]) -> DVec3 {
    DVec3::from_array(point.map(f64::from))
}

fn triangles(mesh: &Mesh) -> impl Iterator<Item = [[f32; 3]; 3]> + '_ {
    mesh.primitives().iter().flat_map(|primitive| {
        primitive
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(move |indices| indices.map(|index| primitive.vertices[index as usize].position))
    })
}

struct Rasterizer {
    remaining: usize,
    depths: Vec<f64>,
    shades: Vec<u8>,
}

impl Rasterizer {
    fn new() -> Self {
        Self {
            remaining: MAX_CANDIDATE_SAMPLES,
            depths: vec![f64::NEG_INFINITY; SAMPLE_SIZE * SAMPLE_SIZE],
            shades: vec![0; SAMPLE_SIZE * SAMPLE_SIZE],
        }
    }

    fn draw(&mut self, triangle: [DVec3; 3], center: DVec2, scale: f64) -> bool {
        let [a, b, c] = triangle.map(|point| {
            (point.truncate() - center) * scale + DVec2::splat(SAMPLE_SIZE as f64 * 0.5)
        });
        let area = (b - a).perp_dot(c - a);
        if area.abs() < 1e-8 {
            return true;
        }
        let min = a.min(b).min(c).floor().max(DVec2::ZERO);
        let max = a.max(b).max(c).ceil().min(DVec2::splat(SAMPLE_SIZE as f64));
        let x_range = min.x as usize..max.x as usize;
        let y_range = min.y as usize..max.y as usize;
        let Some(remaining) = self.remaining.checked_sub(x_range.len() * y_range.len()) else {
            return false;
        };
        self.remaining = remaining;

        let normal = (triangle[1] - triangle[0])
            .cross(triangle[2] - triangle[0])
            .normalize_or_zero()
            * area.signum();
        let shade = (112.0 + 112.0 * normal.dot(LIGHT).max(0.0)).round() as u8;
        let inverse_area = area.recip();
        for y in y_range {
            for x in x_range.clone() {
                let point = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
                let wa = (c - b).perp_dot(point - b) * inverse_area;
                let wb = (a - c).perp_dot(point - c) * inverse_area;
                let wc = (b - a).perp_dot(point - a) * inverse_area;
                if wa >= 0.0 && wb >= 0.0 && wc >= 0.0 {
                    let depth = triangle[2].z
                        + wa * (triangle[0].z - triangle[2].z)
                        + wb * (triangle[1].z - triangle[2].z);
                    let index = y * SAMPLE_SIZE + x;
                    if depth > self.depths[index] {
                        self.depths[index] = depth;
                        self.shades[index] = shade;
                    }
                }
            }
        }
        true
    }

    fn finish(self) -> Option<ColorImage> {
        if self.shades.iter().all(|&shade| shade == 0) {
            return None;
        }

        let mut pixels = Vec::with_capacity(SIZE * SIZE);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let i = y * 2 * SAMPLE_SIZE + x * 2;
                let samples = [
                    self.shades[i],
                    self.shades[i + 1],
                    self.shades[i + SAMPLE_SIZE],
                    self.shades[i + SAMPLE_SIZE + 1],
                ];
                let gray = ((samples.into_iter().map(u16::from).sum::<u16>() + 2) / 4) as u8;
                let covered = samples.into_iter().filter(|&shade| shade != 0).count();
                let alpha = ((covered * 255 + 2) / 4) as u8;
                pixels.push(Color32::from_rgba_premultiplied(gray, gray, gray, alpha));
            }
        }
        Some(ColorImage::new([SIZE, SIZE], pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_asset::{MeshPrimitive, MeshVertex};

    fn mesh(points: &[[f32; 3]], indices: Vec<u32>) -> Mesh {
        Mesh::new(vec![MeshPrimitive {
            vertices: points
                .iter()
                .map(|&position| MeshVertex {
                    position,
                    normal: [0.0; 3],
                    uv: [0.0; 2],
                    color: [1.0; 4],
                })
                .collect(),
            indices,
            material: Default::default(),
            sidedness: Default::default(),
            uv_sets: None,
        }])
        .unwrap()
    }

    #[test]
    fn geometry_preview_fits_flat_indexed_surfaces() {
        for axis in 0..3 {
            let mut points = [[0.0; 3]; 4];
            points[1][(axis + 1) % 3] = 1.0;
            points[2][(axis + 2) % 3] = 1.0;
            points[3] = [1e30; 3];
            let with_unused_vertex = mesh(&points, vec![0, 1, 2]);
            let without_unused_vertex = mesh(&points[..3], vec![0, 2, 1]);
            let progress = JobProgress::default();
            let image = draw(&with_unused_vertex, &progress).unwrap().unwrap();
            assert_eq!(image.size, [SIZE, SIZE]);
            assert_eq!(image.pixels[0], Color32::TRANSPARENT);
            assert!(image.pixels.iter().filter(|color| color.a() == 255).count() > 1_000);
            assert_eq!(
                draw(&without_unused_vertex, &progress).unwrap(),
                Some(image)
            );
        }
    }

    #[test]
    fn geometry_preview_preserves_nearer_surface_in_either_order() {
        let front = [
            DVec3::new(-40.0, -40.0, 10.0),
            DVec3::new(40.0, -40.0, 10.0),
            DVec3::new(0.0, 40.0, 10.0),
        ];
        let mut back = front.map(|point| DVec3::new(point.x, point.y, 0.0));
        back[0].z = -80.0;
        let render = |triangles: &[[DVec3; 3]]| {
            let mut raster = Rasterizer::new();
            for &triangle in triangles {
                assert!(raster.draw(triangle, DVec2::ZERO, 1.0));
            }
            raster.finish().unwrap()
        };
        let visible = render(&[front]);
        assert_ne!(visible, render(&[back]));
        assert_eq!(visible, render(&[front, back]));
        assert_eq!(visible, render(&[back, front]));
    }

    #[test]
    fn geometry_preview_omits_degenerate_or_over_budget_meshes() {
        let point = [[0.0; 3]];
        let progress = JobProgress::default();
        assert!(
            draw(&mesh(&point, vec![0; 3]), &progress)
                .unwrap()
                .is_none()
        );
        let over_limit = mesh(&point, vec![0; (MAX_TRIANGLES + 1) * 3]);
        assert!(draw(&over_limit, &progress).unwrap().is_none());

        let mut raster = Rasterizer::new();
        raster.remaining = 15;
        let triangle = [DVec3::ZERO, DVec3::X * 4.0, DVec3::Y * 4.0];
        assert!(!raster.draw(triangle, DVec2::ZERO, 1.0));
        assert!(raster.finish().is_none());
    }
}
