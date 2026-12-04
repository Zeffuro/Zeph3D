use std::ops::Range;

use anyhow::{Context, Result, ensure};

use crate::{
    AlphaMode, Draw, DrawTexture, Frame, LightingVertex, ResidentVisibilityInstances,
    VisibilityMesh,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadianceTriangle {
    pub vertices: [RadianceVertex; 3],
    pub material: Option<DrawTexture>,
    pub alpha: AlphaMode,
    pub double_sided: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadianceVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 4],
    /// Linear emission for flat and solid surfaces, or the factor for a material's emissive map.
    pub emissive: [f32; 3],
    /// Base-color texture coordinates, also used for alpha coverage.
    pub uv: [f32; 2],
}

/// Collect world-space HDR triangle lists, using base-detail indices and active resident placements
/// independently of the current camera. Textured hits retain their material and alpha routing.
pub fn collect(frame: Frame<'_>, limit: usize) -> Result<Vec<RadianceTriangle>> {
    let lighting = frame
        .lighting
        .context("radiance geometry requires an HDR frame")?;
    let indexed = frame
        .visibility
        .map(|visibility| {
            let mesh = visibility
                .mesh()
                .filter(|mesh| mesh.material_vertex_count().is_some())
                .context("radiance geometry requires an indexed material mesh for visibility")?;
            let residents = visibility
                .resident_instances()
                .context("radiance geometry requires indexed resident placements")?;
            Ok::<_, anyhow::Error>(IndexedGeometry {
                mesh,
                residents,
                draws: frame.draws,
            })
        })
        .transpose()?;
    frame
        .validate()
        .context("invalid HDR radiance geometry frame")?;

    let flat_count = add_triangles(0, lighting.vertices.len() / 3, 1, limit)?;
    let count = if let Some(indexed) = &indexed {
        indexed.triangle_count(flat_count, limit)?
    } else {
        frame
            .draws
            .iter()
            .filter(|draw| draw.lighting_material_bindings().is_some())
            .try_fold(flat_count, |count, draw| {
                add_triangles(count, draw.vertex_count as usize / 3, 1, limit)
            })?
    };
    let mut output = Vec::new();
    output
        .try_reserve_exact(count)
        .context("reserve radiance geometry triangles")?;
    output.extend(
        lighting
            .vertices
            .as_chunks::<3>()
            .0
            .iter()
            .map(flat_triangle),
    );
    if let Some(indexed) = indexed {
        if let Some(indices) = indexed.mesh.wide_indices() {
            indexed.append(indices, &mut output, count - flat_count)?;
        } else {
            indexed.append(indexed.mesh.indices(), &mut output, count - flat_count)?;
        }
    } else {
        append_streamed(frame, &mut output);
    }
    Ok(output)
}

pub(crate) fn flat_triangle(vertices: &[LightingVertex; 3]) -> RadianceTriangle {
    RadianceTriangle {
        vertices: vertices.map(|vertex| {
            let [red, green, blue, _] = vertex.albedo_metallic;
            RadianceVertex {
                position: vertex.position,
                normal: vertex.normal,
                color: [red, green, blue, 1.0],
                emissive: [red, green, blue].map(|value| value * vertex.emission),
                uv: [0.0; 2],
            }
        }),
        material: None,
        alpha: AlphaMode::Opaque,
        double_sided: true,
    }
}

fn add_triangles(count: usize, triangles: usize, instances: usize, limit: usize) -> Result<usize> {
    triangles
        .checked_mul(instances)
        .and_then(|added| count.checked_add(added))
        .filter(|&count| count <= limit)
        .with_context(|| format!("radiance geometry exceeds the {limit}-triangle budget"))
}

fn position_lanes([x, y, z, _]: [f32; 4]) -> [f32; 3] {
    [x, y, z]
}

fn draw_range(draw: Draw) -> Range<usize> {
    let first = draw.first_vertex as usize;
    first..first + draw.vertex_count as usize
}

fn append_streamed(frame: Frame<'_>, output: &mut Vec<RadianceTriangle>) {
    for &draw in frame.draws {
        if draw.lighting_material_bindings().is_none() {
            continue;
        }
        let range = draw_range(draw);
        let details = &frame.material_details[range.clone()];
        for (vertices, details) in frame.vertices[range]
            .as_chunks::<3>()
            .0
            .iter()
            .zip(details.as_chunks::<3>().0)
        {
            // Sidedness and emission factors use the provoking vertex in the HDR shader.
            let emissive = position_lanes(details[0].emissive_occlusion);
            output.push(RadianceTriangle {
                vertices: vertices.map(|vertex| RadianceVertex {
                    position: position_lanes(vertex.clip_position),
                    normal: position_lanes(vertex.normal_roughness),
                    color: vertex.color,
                    emissive,
                    uv: vertex.uv,
                }),
                material: draw.texture,
                alpha: draw.alpha,
                double_sided: vertices[0].view_metallic[0] != 1.0,
            });
        }
    }
}

struct IndexedGeometry<'a> {
    mesh: &'a VisibilityMesh,
    residents: &'a ResidentVisibilityInstances,
    draws: &'a [Draw],
}

impl IndexedGeometry<'_> {
    fn groups(&self) -> impl Iterator<Item = (&[Draw], Range<usize>)> {
        let draw_ends = self.mesh.draw_group_ends();
        draw_ends
            .iter()
            .zip(self.residents.group_ends())
            .map(|(&draw, &slot)| (draw as usize, slot as usize))
            .chain(
                draw_ends
                    .is_empty()
                    .then_some((self.draws.len(), self.residents.len())),
            )
            .scan(
                (0, 0),
                |(first_draw, first_slot), (last_draw, last_slot)| {
                    let group = (&self.draws[*first_draw..last_draw], *first_slot..last_slot);
                    (*first_draw, *first_slot) = (last_draw, last_slot);
                    Some(group)
                },
            )
    }

    fn triangle_count(&self, count: usize, limit: usize) -> Result<usize> {
        self.groups().try_fold(count, |count, (draws, slots)| {
            let active = slots
                .filter(|&slot| self.residents.slot_active(slot))
                .count();
            let triangles = draws
                .iter()
                .map(|draw| draw.vertex_count as usize / 3)
                .sum();
            add_triangles(count, triangles, active, limit)
        })
    }

    fn append<I: Copy + Into<u32>>(
        &self,
        indices: &[I],
        output: &mut Vec<RadianceTriangle>,
        indexed_count: usize,
    ) -> Result<()> {
        if indexed_count == 0 {
            return Ok(());
        }
        let vertex_count = self
            .mesh
            .material_vertex_count()
            .context("missing indexed vertices")?;
        let mut vertex = self
            .mesh
            .material_vertex_reader()
            .context("missing indexed vertices")?;
        let mut active = Vec::new();
        active
            .try_reserve_exact(self.residents.len().min(indexed_count))
            .context("reserve radiance geometry placements")?;
        for (draws, slots) in self.groups() {
            active.clear();
            active.extend(slots.filter(|&slot| self.residents.slot_active(slot)));
            for &draw in draws.iter().filter(|_| !active.is_empty()) {
                let triangles = indices
                    .get(draw_range(draw))
                    .context("invalid radiance index range")?;
                for &slot in &active {
                    let instance = self.residents.instance(slot);
                    let basis = self.residents.basis(slot);
                    for triangle in triangles.as_chunks::<3>().0 {
                        let triangle = triangle.map(|index| Into::<u32>::into(index) as usize);
                        ensure!(
                            triangle.iter().all(|&index| index < vertex_count),
                            "radiance index references a missing material vertex"
                        );
                        let vertices = triangle.map(&mut vertex);
                        let emissive = position_lanes(vertices[0].emissive_occlusion);
                        let double_sided =
                            draw.is_solid_hdr_material() || vertices[0].surface[3] != 1.0;
                        let vertices = vertices.map(|vertex| RadianceVertex {
                            position: instance.world_position(vertex.position, basis),
                            normal: basis.map_or_else(
                                || position_lanes(vertex.normal_roughness),
                                |basis| basis.normal(position_lanes(vertex.normal_roughness)),
                            ),
                            color: std::array::from_fn(|channel| {
                                vertex.color[channel] * instance.color[channel]
                            }),
                            emissive,
                            uv: vertex.uv,
                        });
                        ensure!(
                            vertices
                                .iter()
                                .flat_map(|vertex| vertex.position)
                                .all(f32::is_finite),
                            "invalid transformed radiance position"
                        );
                        output.push(RadianceTriangle {
                            vertices,
                            material: draw.texture,
                            alpha: draw.alpha,
                            double_sided,
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
