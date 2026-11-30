use anyhow::{Result, ensure};

use crate::{AlphaMode, DrawTexture, Frame, LightingVertex, radiance_geometry};

mod geometry;
mod indexed;
mod layout;
mod materials;
mod shaders;
pub use indexed::IndexedSurface;
pub use materials::{
    MAX_TRANSPORT_TEXELS, MAX_TRANSPORT_TEXTURE_DIMENSION, MAX_TRANSPORT_TEXTURES,
    MaterialTriangle, TextureSample, TransportTexture,
};
pub use shaders::{CACHE_SHADER, RECONSTRUCT_SHADER, SCATTER_SHADER, TRAVERSAL_SHADER};

pub const MAX_TRANSPORT_TRIANGLES: usize = 8_192;
const WORKLOAD_LIMIT: u64 = 128 * 1024 * 1024;
pub const MIN_RAYS_PER_RECEIVER: u32 = 64;
pub const MAX_RAYS_PER_RECEIVER: u32 = 256;
const SCALE: u32 = 4_096;
const LEVELS: usize = 4;
const GRIDS: [[u32; 2]; LEVELS] = [[4, 2], [8, 4], [16, 8], [32, 16]];
const SPACING: [f32; LEVELS] = [0.20, 0.40, 0.80, 1.60];
const DISTANCES: [f32; LEVELS] = [0.65, 1.6, 3.4, 8.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buffer {
    Scene,
    Rays,
    Tallies,
    Packet,
    Spatial,
    Lighting,
}

impl Buffer {
    pub const ALL: [Self; 6] = [
        Self::Scene,
        Self::Rays,
        Self::Tallies,
        Self::Packet,
        Self::Spatial,
        Self::Lighting,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Clear,
    Trace,
    Deposit,
    Count,
    Prefix,
    Pack,
    Spatial,
    Resolve,
}

impl Stage {
    pub const ALL: [Self; 8] = [
        Self::Clear,
        Self::Trace,
        Self::Deposit,
        Self::Count,
        Self::Prefix,
        Self::Pack,
        Self::Spatial,
        Self::Resolve,
    ];

    pub fn entry(self, parallel_pack: bool) -> &'static str {
        match self {
            Self::Clear => "clear_tallies",
            Self::Trace => "trace_authored_rays",
            Self::Deposit => "deposit_authored_intervals",
            Self::Count => "count_resident_sites",
            Self::Prefix => "prefix_resident_sites",
            Self::Pack if parallel_pack => "pack_resident_parallel",
            Self::Pack => "pack_resident_serial",
            Self::Spatial => "spatial",
            Self::Resolve => "resolve",
        }
    }

    pub fn bindings(self) -> &'static [(u32, Buffer)] {
        use Buffer::*;
        match self {
            Self::Clear => &[(0, Scene), (2, Tallies)],
            Self::Trace => &[(0, Scene), (1, Rays)],
            Self::Deposit => &[(0, Scene), (1, Rays), (2, Tallies)],
            Self::Count | Self::Pack => &[(0, Scene), (1, Rays), (2, Tallies), (5, Packet)],
            Self::Prefix => &[(0, Scene), (5, Packet)],
            Self::Spatial => &[(0, Packet), (1, Spatial)],
            Self::Resolve => &[(0, Packet), (1, Spatial), (2, Lighting)],
        }
    }

    pub fn shader(self) -> &'static str {
        match self {
            Self::Spatial | Self::Resolve => RECONSTRUCT_SHADER,
            _ => CACHE_SHADER,
        }
    }
}

pub struct Plan {
    scene: Vec<u32>,
    packet_header: [u32; 16],
    packet_tail: Vec<u32>,
    receiver_map: Vec<u32>,
    flat_vertex_count: u32,
    material_vertex_count: u32,
    indexed_lookup: Vec<u32>,
    sizes: [u64; Buffer::ALL.len()],
    receivers: u32,
    rays: u32,
    sites: u32,
    dense_bins: u32,
    spatial_entries: u32,
}

impl Plan {
    /// Build the camera-independent workload for opaque untextured HDR transport.
    /// The result maps the flat vertex stream to reconstructed receiver slots.
    pub fn from_frame(frame: Frame<'_>, rays_per_receiver: u32) -> Result<Option<Self>> {
        validate_rays(rays_per_receiver)?;
        let Some(lighting) = frame.lighting else {
            return Ok(None);
        };
        if lighting.vertices.is_empty() {
            return Ok(None);
        }
        let triangles = radiance_geometry::collect(frame, MAX_TRANSPORT_TRIANGLES)?;
        ensure!(
            triangles.iter().all(|triangle| {
                triangle.alpha == AlphaMode::Opaque
                    && matches!(
                        triangle.material,
                        None | Some(DrawTexture::SolidMaterial { .. })
                    )
            }),
            "3D radiance currently requires opaque untextured geometry"
        );
        Self::prepare(
            lighting.vertices,
            geometry::Triangles::Flat(&triangles),
            None,
            &[],
            rays_per_receiver,
        )
    }

    /// Prepare a static authored scene whose complete geometry is the flat HDR stream.
    pub fn from_flat_vertices(
        vertices: &[LightingVertex],
        rays_per_receiver: u32,
    ) -> Result<Option<Self>> {
        validate_rays(rays_per_receiver)?;
        let (triangles, remainder) = vertices.as_chunks::<3>();
        ensure!(
            remainder.is_empty() && triangles.len() <= MAX_TRANSPORT_TRIANGLES,
            "expected flat HDR triangles within the 3D radiance budget"
        );
        let triangles: Vec<_> = triangles
            .iter()
            .map(radiance_geometry::flat_triangle)
            .collect();
        Self::prepare(
            vertices,
            geometry::Triangles::Flat(&triangles),
            None,
            &[],
            rays_per_receiver,
        )
    }

    /// Prepare transport from flat and authored material triangles, with flat receivers.
    /// Triangle IDs start with the flat triangles, then use indices in the material slice.
    /// Blend triangles are omitted from transport.
    pub fn from_material_triangles(
        vertices: &[LightingVertex],
        materials: &[MaterialTriangle],
        textures: &[TransportTexture<'_>],
        rays_per_receiver: u32,
    ) -> Result<Option<Self>> {
        Self::prepare_materials(vertices, materials, textures, None, &[], rays_per_receiver)
    }

    /// Prepare transport and scatter lighting to the original streamed draw ranges.
    /// The triangle starts refer to the material vertex stream, including any blend gaps.
    pub fn from_streamed_material_triangles(
        vertices: &[LightingVertex],
        materials: &[MaterialTriangle],
        textures: &[TransportTexture<'_>],
        material_vertex_count: u32,
        triangle_starts: &[u32],
        rays_per_receiver: u32,
    ) -> Result<Option<Self>> {
        Self::prepare_materials(
            vertices,
            materials,
            textures,
            Some(geometry::MaterialStream {
                count: material_vertex_count,
                triangle_starts,
            }),
            &[],
            rays_per_receiver,
        )
    }

    /// Cache indexed transport from base-detail triangles and receivers from every draw detail level.
    pub fn from_indexed_mesh(
        vertices: &[LightingVertex],
        mesh: &crate::VisibilityMesh,
        instances: &crate::ResidentVisibilityInstances,
        surfaces: &[IndexedSurface],
        textures: &[TransportTexture<'_>],
        rays_per_receiver: u32,
    ) -> Result<Option<Self>> {
        validate_rays(rays_per_receiver)?;
        let mapped = indexed::prepare(mesh, instances, surfaces, vertices.len() / 3)?;
        Self::prepare_materials(
            vertices,
            &mapped.triangles,
            textures,
            None,
            &mapped.receivers,
            rays_per_receiver,
        )
    }

    fn prepare_materials(
        vertices: &[LightingVertex],
        materials: &[MaterialTriangle],
        textures: &[TransportTexture<'_>],
        stream: Option<geometry::MaterialStream<'_>>,
        indexed: &[indexed::Corner],
        rays_per_receiver: u32,
    ) -> Result<Option<Self>> {
        validate_rays(rays_per_receiver)?;
        let (flat, remainder) = vertices.as_chunks::<3>();
        ensure!(
            remainder.is_empty()
                && flat.len().saturating_add(materials.len()) <= MAX_TRANSPORT_TRIANGLES,
            "expected flat and material HDR triangles within the 3D radiance budget"
        );
        ensure!(
            textures.len() <= MAX_TRANSPORT_TEXTURES,
            "3D radiance texture count budget exceeded"
        );
        let flat: Vec<_> = flat.iter().map(radiance_geometry::flat_triangle).collect();
        Self::prepare(
            vertices,
            geometry::Triangles::Material {
                flat: &flat,
                triangles: materials,
                textures,
            },
            stream,
            indexed,
            rays_per_receiver,
        )
    }

    fn prepare(
        vertices: &[LightingVertex],
        triangles: geometry::Triangles<'_>,
        stream: Option<geometry::MaterialStream<'_>>,
        indexed: &[indexed::Corner],
        rays_per_receiver: u32,
    ) -> Result<Option<Self>> {
        let max_emission = triangles
            .iter()
            .flat_map(|(_, triangle)| triangle.vertices)
            .flat_map(|vertex| vertex.emissive)
            .fold(0.0_f32, f32::max);
        if max_emission == 0.0 {
            return Ok(None);
        }
        let (mut receivers, mut receiver_map, mut receiver_keys) =
            geometry::receivers_with_keys(vertices, triangles, stream)?;
        let lookup = indexed::lookup(
            indexed,
            &mut receivers,
            &mut receiver_map,
            &mut receiver_keys,
        )?;
        if receivers.is_empty() {
            return Ok(None);
        }
        let mut geometry = triangles.pack()?;
        if geometry[1] == 0 {
            return Ok(None);
        }
        let materials = match triangles {
            geometry::Triangles::Flat(_) => None,
            geometry::Triangles::Material {
                flat,
                triangles,
                textures,
            } => materials::Packet::new(&mut geometry, flat.len(), triangles, textures)?,
        };
        let mut plan = layout::build(
            &receivers,
            receiver_map,
            geometry,
            materials,
            lookup,
            rays_per_receiver,
            max_emission,
        )?;
        plan.flat_vertex_count = vertices.len() as u32;
        plan.material_vertex_count = stream.map_or(0, |stream| stream.count);
        Ok(Some(plan))
    }

    pub fn scene_words(&self) -> &[u32] {
        &self.scene
    }

    pub fn packet_uploads(&self) -> [(u64, &[u32]); 2] {
        [
            (0, &self.packet_header),
            (u64::from(self.packet_header[5]) * 4, &self.packet_tail),
        ]
    }

    pub fn receiver_map(&self) -> &[u32] {
        &self.receiver_map
    }

    pub fn flat_vertex_count(&self) -> u32 {
        self.flat_vertex_count
    }

    pub fn material_vertex_count(&self) -> u32 {
        self.material_vertex_count
    }

    pub fn material_vertex_offset(&self) -> u64 {
        u64::from(self.flat_vertex_count()) * size_of::<[f32; 4]>() as u64
    }

    pub fn indexed_lookup_words(&self) -> &[u32] {
        &self.indexed_lookup
    }

    pub fn indexed_lookup_offset(&self) -> u64 {
        self.receiver_map.len() as u64 * size_of::<[f32; 4]>() as u64
    }

    pub fn buffer_size(&self, buffer: Buffer) -> u64 {
        self.sizes[buffer as usize]
    }

    /// Capacity for the compute buffers. Dispatch and packet offsets still come from the plan.
    pub fn buffer_capacities(
        &self,
        previous: Option<[u64; Buffer::ALL.len()]>,
        storage_limit: u64,
    ) -> [u64; Buffer::ALL.len()] {
        let variable = [Buffer::Scene, Buffer::Tallies, Buffer::Packet];
        let scatter = 20 * self.receiver_map.len() as u64 + 4 * self.indexed_lookup.len() as u64;
        let available = WORKLOAD_LIMIT - scatter;
        let mut capacities = self.sizes;
        if let Some(previous) = previous {
            for role in variable {
                let i = role as usize;
                if previous[i] <= storage_limit.min(available) {
                    capacities[i] = capacities[i].max(previous[i]);
                }
            }
        }
        if capacities.iter().sum::<u64>() > available {
            return self.sizes;
        }
        let mut remaining = available - capacities.iter().sum::<u64>();
        for role in variable {
            let i = role as usize;
            if previous.is_some_and(|old| old[i] == capacities[i]) {
                continue;
            }
            let grown = capacities[i].next_power_of_two();
            let added = grown - capacities[i];
            if grown <= storage_limit && added <= remaining {
                capacities[i] = grown;
                remaining -= added;
            }
        }
        capacities
    }

    pub fn groups(&self, stage: Stage, parallel_pack: bool) -> u32 {
        match stage {
            Stage::Clear => self.dense_bins.div_ceil(64),
            Stage::Trace | Stage::Deposit => self.rays.div_ceil(64),
            Stage::Count => self.sites.div_ceil(64),
            Stage::Prefix => 1,
            Stage::Pack if parallel_pack => self.sites,
            Stage::Pack => self.sites.div_ceil(64),
            Stage::Spatial => self.spatial_entries.div_ceil(64),
            Stage::Resolve => self.receivers,
        }
    }
}

pub fn validate_rays(count: u32) -> Result<()> {
    ensure!(
        (MIN_RAYS_PER_RECEIVER..=MAX_RAYS_PER_RECEIVER).contains(&count),
        "3D radiance requires {MIN_RAYS_PER_RECEIVER} to {MAX_RAYS_PER_RECEIVER} rays per receiver"
    );
    Ok(())
}

#[cfg(test)]
mod tests;
