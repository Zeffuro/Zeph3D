use std::collections::BTreeMap;

use anyhow::Result;
use eframe::egui::{Color32, ColorImage};
use glam::{DVec2, DVec3};
use zeph_asset::{AssetId, Mesh, MeshMaterials, MeshVertex, SkinAsset, Texture};

use super::JobProgress;

mod material;
use material::{Map, Surface};

const SIZE: usize = 144;
const SAMPLE_SIZE: usize = SIZE * 2;
const PADDING: f64 = 12.0;
const MAX_TRIANGLES: usize = 200_000;
const MAX_CANDIDATE_SAMPLES: usize = 12_000_000;
const LIGHT: DVec3 = DVec3::new(-0.36, -0.48, 0.80);

pub(in crate::editor::assets) fn draw(
    mesh: &Mesh,
    progress: &JobProgress,
    external: impl Fn(&AssetId) -> Option<Texture>,
) -> Result<Option<ColorImage>> {
    progress.check()?;
    let triangle_count = mesh
        .primitives()
        .iter()
        .map(|primitive| primitive.indices.len() / 3)
        .sum::<usize>();
    if triangle_count > MAX_TRIANGLES {
        return Ok(None);
    }
    let table = mesh.imported_materials();
    let maps = material::maps(table, progress, external)?;
    draw_triangles(
        || {
            mesh.primitives()
                .iter()
                .enumerate()
                .flat_map(|(slot, primitive)| {
                    surfaces(
                        &primitive.indices,
                        move |i| primitive.vertices[i],
                        table,
                        &maps,
                        slot,
                    )
                })
        },
        progress,
    )
}

pub(in crate::editor::assets) fn draw_skin(
    skin: &SkinAsset,
    progress: &JobProgress,
    external: impl Fn(&AssetId) -> Option<Texture>,
) -> Result<Option<ColorImage>> {
    progress.check()?;
    let indices = skin.indices();
    let count = indices.len() / 3;
    if count > MAX_TRIANGLES {
        return Ok(None);
    }
    let vertex = |i: usize| skin.vertices()[i].vertex;
    let Some(skin_surfaces) = skin.surfaces() else {
        let empty = BTreeMap::new();
        return draw_triangles(|| surfaces(indices, vertex, None, &empty, 0), progress);
    };
    let table = skin_surfaces.materials.as_ref();
    let maps = material::maps(table, progress, external)?;
    let map_table = &maps;
    draw_triangles(
        || {
            let mut start = 0;
            skin_surfaces
                .primitives
                .iter()
                .enumerate()
                .flat_map(move |(slot, section)| {
                    let end = start + section.index_count;
                    let section_indices = &indices[start..end];
                    start = end;
                    surfaces(section_indices, vertex, table, map_table, slot)
                })
        },
        progress,
    )
}

fn draw_triangles<'a, I>(
    triangles: impl Fn() -> I,
    progress: &JobProgress,
) -> Result<Option<ColorImage>>
where
    I: Iterator<Item = Surface<'a>>,
{
    progress.check()?;
    let mut indexed = triangles();
    let Some(first) = indexed.next() else {
        return Ok(None);
    };
    let origin = position(first.corners[0].position);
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
        for point in triangle.corners.map(|vertex| project(vertex.position)) {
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
    for triangle in triangles() {
        progress.check()?;
        let projected = triangle.corners.map(|vertex| project(vertex.position));
        if !raster.draw(projected, center, scale, &triangle) {
            return Ok(None);
        }
    }
    progress.check()?;
    Ok(raster.finish())
}

fn position(point: [f32; 3]) -> DVec3 {
    DVec3::from_array(point.map(f64::from))
}

fn surfaces<'a>(
    indices: &'a [u32],
    vertex: impl Fn(usize) -> MeshVertex + 'a,
    table: Option<&'a MeshMaterials>,
    maps: &'a BTreeMap<AssetId, Map>,
    section: usize,
) -> impl Iterator<Item = Surface<'a>> + 'a {
    let material = table.and_then(|table| {
        table.primitive_materials[section].map(|slot| &table.materials[usize::from(slot)])
    });
    let map = material
        .and_then(|material| material.base_color_texture.as_ref())
        .and_then(|id| maps.get(id));
    indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(move |indices| Surface {
            corners: indices.map(|index| vertex(index as usize)),
            material,
            map,
        })
}

struct Rasterizer {
    remaining: usize,
    depths: Vec<f64>,
    colors: Vec<[u8; 4]>,
}

impl Rasterizer {
    fn new() -> Self {
        Self {
            remaining: MAX_CANDIDATE_SAMPLES,
            depths: vec![f64::NEG_INFINITY; SAMPLE_SIZE * SAMPLE_SIZE],
            colors: vec![[0; 4]; SAMPLE_SIZE * SAMPLE_SIZE],
        }
    }

    fn draw(
        &mut self,
        triangle: [DVec3; 3],
        center: DVec2,
        scale: f64,
        surface: &Surface<'_>,
    ) -> bool {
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
                    if depth > self.depths[index]
                        && let Some(color) = surface.color([wa, wb, wc], shade)
                    {
                        self.depths[index] = depth;
                        self.colors[index] = color;
                    }
                }
            }
        }
        true
    }

    fn finish(self) -> Option<ColorImage> {
        if self.colors.iter().all(|color| color[3] == 0) {
            return None;
        }

        let mut pixels = Vec::with_capacity(SIZE * SIZE);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let i = y * 2 * SAMPLE_SIZE + x * 2;
                let samples = [
                    self.colors[i],
                    self.colors[i + 1],
                    self.colors[i + SAMPLE_SIZE],
                    self.colors[i + SAMPLE_SIZE + 1],
                ];
                let [r, g, b, a] = std::array::from_fn(|channel| {
                    ((samples
                        .iter()
                        .map(|sample| u16::from(sample[channel]))
                        .sum::<u16>()
                        + 2)
                        / 4) as u8
                });
                pixels.push(Color32::from_rgba_premultiplied(r, g, b, a));
            }
        }
        Some(ColorImage::new([SIZE, SIZE], pixels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_asset::{MeshPrimitive, MeshVertex};

    fn neutral() -> Surface<'static> {
        Surface {
            corners: [MeshVertex {
                position: [0.0; 3],
                normal: [0.0; 3],
                uv: [0.0; 2],
                color: [1.0; 4],
            }; 3],
            material: None,
            map: None,
        }
    }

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
            let image = draw(&with_unused_vertex, &progress, |_| None)
                .unwrap()
                .unwrap();
            assert_eq!(image.size, [SIZE, SIZE]);
            assert_eq!(image.pixels[0], Color32::TRANSPARENT);
            assert!(image.pixels.iter().filter(|color| color.a() == 255).count() > 1_000);
            assert_eq!(
                draw(&without_unused_vertex, &progress, |_| None).unwrap(),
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
                assert!(raster.draw(triangle, DVec2::ZERO, 1.0, &neutral()));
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
            draw(&mesh(&point, vec![0; 3]), &progress, |_| None)
                .unwrap()
                .is_none()
        );
        let over_limit = mesh(&point, vec![0; (MAX_TRIANGLES + 1) * 3]);
        assert!(draw(&over_limit, &progress, |_| None).unwrap().is_none());

        let mut raster = Rasterizer::new();
        raster.remaining = 15;
        let triangle = [DVec3::ZERO, DVec3::X * 4.0, DVec3::Y * 4.0];
        assert!(!raster.draw(triangle, DVec2::ZERO, 1.0, &neutral()));
        assert!(raster.finish().is_none());
    }
}
