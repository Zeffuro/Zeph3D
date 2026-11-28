use std::ops::RangeInclusive;

use anyhow::{Result, ensure};
use glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use zeph_asset::{MeshMaterial, MeshVertex};
use zeph_physics::{BodyDesc3d, BodyHandle, BodyKind, CollisionLayers, PhysicsWorld3d};
use zeph_rhi::{LightingVertex, Vertex};

use crate::{
    materials::{Surface, View},
    validate_color,
};

pub(crate) const MAX_SAMPLES: u16 = 25;
pub(crate) const CELL_SIZES: RangeInclusive<f32> = 0.125..=8.0;
const HEIGHT_LIMIT: f32 = 16.0;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainSettings {
    pub origin: [f32; 3],
    pub cell_size: f32,
    pub width: u16,
    pub depth: u16,
    pub heights: Vec<f32>,
    pub low_color: [f32; 3],
    pub high_color: [f32; 3],
}

impl Default for TerrainSettings {
    fn default() -> Self {
        Self {
            origin: [-4.0, 0.0, -4.0],
            cell_size: 0.5,
            width: 17,
            depth: 17,
            heights: vec![0.0; 17 * 17],
            low_color: [0.105, 0.285, 0.18],
            high_color: [0.53, 0.42, 0.25],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainBrush {
    pub center: [f32; 2],
    pub radius: f32,
    pub amount: f32,
}

impl TerrainSettings {
    pub fn validate(&self) -> Result<()> {
        self.validate_geometry()?;
        validate_color(self.low_color)?;
        validate_color(self.high_color)?;
        Ok(())
    }

    pub(crate) fn validate_geometry(&self) -> Result<()> {
        ensure!(
            (2..=MAX_SAMPLES).contains(&self.width) && (2..=MAX_SAMPLES).contains(&self.depth),
            "terrain width and depth must be in 2..={MAX_SAMPLES} samples"
        );
        ensure!(
            self.heights.len() == usize::from(self.width) * usize::from(self.depth),
            "terrain requires one height for each sample"
        );
        ensure!(
            self.heights
                .iter()
                .all(|height| (-HEIGHT_LIMIT..=HEIGHT_LIMIT).contains(height)),
            "terrain sample heights must be in -{HEIGHT_LIMIT}..={HEIGHT_LIMIT}"
        );
        ensure!(
            self.origin
                .into_iter()
                .all(|axis| (-10_000.0..=10_000.0).contains(&axis)),
            "terrain origin must be finite and in -10000..=10000"
        );
        ensure!(
            CELL_SIZES.contains(&self.cell_size),
            "terrain cell size must be in 0.125..=8"
        );
        Ok(())
    }

    pub fn surface_height(&self, xz: [f32; 2]) -> Option<f32> {
        if !CELL_SIZES.contains(&self.cell_size) {
            return None;
        }
        let axis = |position: f32, origin: f32, count: u16| {
            let cells = count.checked_sub(1).filter(|&count| count > 0)?;
            let edge = origin + f32::from(cells) * self.cell_size;
            if !(origin..=edge).contains(&position) {
                return None;
            }
            let sample = ((position - origin) / self.cell_size).clamp(0.0, f32::from(cells));
            let cell = (sample as u16).min(cells - 1);
            Some((cell, sample - f32::from(cell)))
        };
        let (x, u) = axis(xz[0], self.origin[0], self.width)?;
        let (z, v) = axis(xz[1], self.origin[2], self.depth)?;
        let [a, b, c, d] = self.cell_corners(x, z);
        let [a, b, c, d] = [
            *self.heights.get(a as usize)?,
            *self.heights.get(b as usize)?,
            *self.heights.get(c as usize)?,
            *self.heights.get(d as usize)?,
        ];
        let height = if u + v <= 1.0 {
            a + (b - a) * u + (c - a) * v
        } else {
            d + (c - d) * (1.0 - u) + (b - d) * (1.0 - v)
        };
        let height = self.origin[1] + height;
        height.is_finite().then_some(height)
    }

    pub fn sculpt(&mut self, brush: TerrainBrush) -> Result<()> {
        self.validate_geometry()?;
        ensure!(
            brush.center.iter().all(|axis| axis.is_finite())
                && (0.125..=16.0).contains(&brush.radius)
                && (-8.0..=8.0).contains(&brush.amount),
            "terrain brush needs a finite center, radius in 0.125..=16 and amount in -8..=8"
        );
        let origin = Vec2::new(self.origin[0], self.origin[2]);
        let center = Vec2::from_array(brush.center);
        let width = usize::from(self.width);
        for (index, height) in self.heights.iter_mut().enumerate() {
            let point =
                origin + Vec2::new((index % width) as f32, (index / width) as f32) * self.cell_size;
            let distance = point.distance(center);
            if distance < brush.radius {
                let t = 1.0 - distance / brush.radius;
                let weight = t * t * (3.0 - 2.0 * t);
                *height = (*height + brush.amount * weight).clamp(-HEIGHT_LIMIT, HEIGHT_LIMIT);
            }
        }
        Ok(())
    }

    pub(super) fn vertex_budget(&self) -> usize {
        usize::from(self.width.saturating_sub(1)) * usize::from(self.depth.saturating_sub(1)) * 6
    }

    fn height_range(&self) -> (f32, f32) {
        self.heights.iter().fold(
            (f32::INFINITY, f32::NEG_INFINITY),
            |(low, high), &height| (low.min(height), high.max(height)),
        )
    }

    pub(super) fn center_and_radius(&self) -> (Vec3, f32) {
        let (low, high) = self.height_range();
        let half = Vec3::new(
            f32::from(self.width - 1) * self.cell_size,
            high - low,
            f32::from(self.depth - 1) * self.cell_size,
        ) * 0.5;
        let center = Vec3::from_array(self.origin) + Vec3::Y * low + half;
        (center, half.length())
    }

    fn cell_corners(&self, x: u16, z: u16) -> [u32; 4] {
        let width = u32::from(self.width);
        let a = u32::from(z) * width + u32::from(x);
        [a, a + 1, a + width, a + width + 1]
    }

    pub(crate) fn cell_triangles(&self, x: u16, z: u16) -> [[u32; 3]; 2] {
        let [a, b, c, d] = self.cell_corners(x, z);
        [[a, c, b], [b, c, d]]
    }

    pub(crate) fn vertex(&self, index: u32) -> Vec3 {
        let width = u32::from(self.width);
        Vec3::new(
            (index % width) as f32 * self.cell_size,
            self.heights[index as usize],
            (index / width) as f32 * self.cell_size,
        )
    }

    fn mesh(&self) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let vertices = (0..self.heights.len() as u32)
            .map(|index| self.vertex(index))
            .collect();
        let mut triangles = Vec::with_capacity(self.vertex_budget() / 3);
        for z in 0..self.depth - 1 {
            for x in 0..self.width - 1 {
                triangles.extend(self.cell_triangles(x, z));
            }
        }
        (vertices, triangles)
    }

    pub(super) fn insert_collider(
        &self,
        world: &mut PhysicsWorld3d,
        mask: u32,
    ) -> Result<BodyHandle> {
        let (vertices, triangles) = self.mesh();
        let body = world.insert_body(BodyDesc3d {
            position: Vec3::from_array(self.origin),
            kind: BodyKind::Static,
            ..Default::default()
        })?;
        if let Err(error) =
            world.insert_static_trimesh(body, vertices, triangles, CollisionLayers::new(mask, mask))
        {
            world.remove_body(body)?;
            return Err(error.into());
        }
        Ok(body)
    }
}

pub(super) struct TerrainMesh {
    origin: Mat4,
    vertices: Vec<MeshVertex>,
    triangles: Vec<[u32; 3]>,
    projected: Vec<Vertex>,
}

impl TerrainMesh {
    pub(super) fn world_triangles(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        let origin = self.origin.w_axis.truncate();
        self.triangles.iter().map(move |triangle| {
            triangle.map(|index| Vec3::from(self.vertices[index as usize].position) + origin)
        })
    }

    pub fn new(terrain: &TerrainSettings) -> Result<Self> {
        terrain.validate()?;
        let (positions, triangles) = terrain.mesh();
        let mut normals = vec![Vec3::ZERO; positions.len()];
        for triangle in &triangles {
            let [a, b, c] = triangle.map(|index| positions[index as usize]);
            let normal = (b - a).cross(c - a);
            for &index in triangle {
                normals[index as usize] += normal;
            }
        }
        let (low, high) = terrain.height_range();
        let low_color = Vec3::from_array(terrain.low_color);
        let high_color = Vec3::from_array(terrain.high_color);
        let vertices: Vec<_> = positions
            .into_iter()
            .zip(normals)
            .map(|(point, normal)| MeshVertex {
                position: point.to_array(),
                normal: normal.normalize().to_array(),
                color: low_color
                    .lerp(high_color, (point.y - low) / (high - low).max(0.001))
                    .extend(1.0)
                    .to_array(),
                uv: [0.0; 2],
            })
            .collect();
        Ok(Self {
            origin: Mat4::from_translation(Vec3::from_array(terrain.origin)),
            projected: Vec::with_capacity(vertices.len()),
            vertices,
            triangles,
        })
    }

    pub fn append(&mut self, view: View, vertices: &mut Vec<Vertex>) {
        let surface = Surface::new(
            view,
            self.origin,
            MeshMaterial {
                metallic: 0.0,
                roughness: 0.92,
            },
        );
        self.projected.clear();
        self.projected.extend(self.vertices.iter().map(|vertex| {
            surface.vertex(
                Vec3::from_array(vertex.position),
                Vec3::from_array(vertex.normal),
                vertex.color,
                vertex.uv,
            )
        }));
        vertices.extend(
            self.triangles
                .as_flattened()
                .iter()
                .map(|&index| self.projected[index as usize]),
        );
    }

    pub fn append_lighting(&self, vertices: &mut Vec<LightingVertex>) {
        let origin = self.origin.w_axis.truncate();
        vertices.extend(self.triangles.as_flattened().iter().map(|&index| {
            let vertex = self.vertices[index as usize];
            let [r, g, b, _] = vertex.color;
            LightingVertex {
                position: (Vec3::from_array(vertex.position) + origin).to_array(),
                normal: vertex.normal,
                albedo_metallic: [r, g, b, 0.0],
                roughness: 0.92,
                emission: 0.0,
            }
        }));
    }

    pub(super) fn lighting_vertex_count(&self) -> usize {
        self.triangles.len() * 3
    }

    pub fn same_lighting_geometry(&self, other: &Self) -> bool {
        self.origin == other.origin
            && self.triangles == other.triangles
            && self.vertices == other.vertices
    }
}

#[cfg(test)]
mod tests;
