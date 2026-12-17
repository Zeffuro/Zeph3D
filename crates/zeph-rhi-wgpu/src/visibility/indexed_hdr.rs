use zeph_rhi::{Frame, VisibilityGroupRanges, VisibilityLodRanges, VisibilityMesh};

use super::{
    DRAW_BYTES, MeshBuffers, ShadowInstances, Visibility, blend::BlendDraws, has_solid_ranges,
    mixed_lod_cull::MixedLodView,
};
use crate::texture::Textures;

#[derive(Clone, Copy)]
pub(crate) enum IndexedCamera<'a> {
    Indirect {
        storage: [&'a wgpu::Buffer; 2],
        arguments: &'a wgpu::Buffer,
        ranges: IndexedIndirectRanges<'a>,
    },
    Direct {
        instances: &'a wgpu::Buffer,
        basis: Option<&'a wgpu::Buffer>,
        ranges: IndexedInstanceRanges<'a>,
    },
    Empty,
}

#[derive(Clone, Copy)]
pub(crate) enum IndexedIndirectRanges<'a> {
    Uniform(u32),
    Counted(&'a super::counted::Counted),
    MixedLods(&'a MixedLodView),
}

impl IndexedIndirectRanges<'_> {
    pub(super) fn pipeline_index(self) -> usize {
        match self {
            Self::Counted(_) => 0,
            Self::Uniform(levels) => usize::from(levels > 1),
            Self::MixedLods(_) => 2,
        }
    }

    fn arguments(self, draw: usize) -> (u64, u32) {
        let (first, levels) = match self {
            Self::Counted(_) => (draw as u64, 1),
            Self::Uniform(levels) => (draw as u64 * u64::from(levels), levels),
            Self::MixedLods(layout) => {
                let (first, levels) = layout.draw_arguments(draw);
                (u64::from(first), levels)
            }
        };
        (first * DRAW_BYTES, levels)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum IndexedInstanceRanges<'a> {
    Full(u32),
    Lods(&'a VisibilityMesh, &'a VisibilityLodRanges),
    Groups(&'a VisibilityMesh, &'a VisibilityGroupRanges),
}

pub(crate) struct IndexedGeometry<'a> {
    mesh: &'a MeshBuffers,
    mesh_layout: Option<&'a VisibilityMesh>,
    pub(crate) camera: IndexedCamera<'a>,
    shadows: Option<&'a ShadowInstances>,
    pub(crate) blend: Option<BlendDraws<'a>>,
    pub(crate) textures: &'a Textures,
}

impl<'a> IndexedCamera<'a> {
    pub(crate) fn slot_stream(self) -> Option<&'a wgpu::Buffer> {
        match self {
            Self::Indirect {
                storage,
                ranges: IndexedIndirectRanges::Counted(_),
                ..
            } => Some(storage[1]),
            _ => None,
        }
    }

    pub(crate) fn single_level_arguments(
        self,
    ) -> Option<(&'a wgpu::Buffer, Option<&'a super::counted::Counted>)> {
        match self {
            Self::Indirect {
                arguments,
                ranges: IndexedIndirectRanges::Uniform(1),
                ..
            } => Some((arguments, None)),
            Self::Indirect {
                arguments,
                ranges: IndexedIndirectRanges::Counted(counted),
                ..
            } => Some((arguments, Some(counted))),
            _ => None,
        }
    }

    pub(crate) fn has_basis(self) -> bool {
        matches!(self, Self::Direct { basis: Some(_), .. })
    }

    pub(crate) fn has_instances(self, draw: usize) -> bool {
        match self {
            Self::Direct {
                ranges: IndexedInstanceRanges::Groups(mesh, groups),
                ..
            } => !groups.range(mesh.draw_group(draw)).is_empty(),
            Self::Empty => false,
            _ => true,
        }
    }

    pub(crate) fn draw(
        self,
        pass: &mut wgpu::RenderPass<'_>,
        range: usize,
        first: u32,
        count: u32,
    ) -> usize {
        match self {
            Self::Indirect {
                arguments, ranges, ..
            } => {
                let (offset, levels) = ranges.arguments(range);
                if levels == 1 {
                    pass.draw_indexed_indirect(arguments, offset);
                } else {
                    pass.multi_draw_indexed_indirect(arguments, offset, levels);
                }
                1
            }
            Self::Direct { ranges, .. } => {
                let base = first..first + count;
                match ranges {
                    IndexedInstanceRanges::Full(count) => {
                        pass.draw_indexed(base, 0, 0..count);
                        1
                    }
                    IndexedInstanceRanges::Lods(mesh, tiers) => {
                        let mut calls = 0;
                        for (tier, instances) in tiers.iter_for_group(mesh.draw_group(range)) {
                            pass.draw_indexed(
                                mesh.lod_index_range(tier, range, base.clone()),
                                0,
                                instances,
                            );
                            calls += 1;
                        }
                        calls
                    }
                    IndexedInstanceRanges::Groups(mesh, groups) => {
                        let instances = groups.range(mesh.draw_group(range));
                        if !instances.is_empty() {
                            pass.draw_indexed(base, 0, instances);
                            1
                        } else {
                            0
                        }
                    }
                }
            }
            Self::Empty => 0,
        }
    }
}

impl<'a> IndexedGeometry<'a> {
    pub(crate) fn bind_shadow_mesh(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.mesh.bind_shadow(pass);
    }

    pub(crate) fn bind_mesh(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.mesh.bind(pass);
    }

    pub(crate) fn shadow(&self, tile: usize, static_seed: bool) -> IndexedCamera<'a> {
        let resident = match self.camera {
            IndexedCamera::Indirect { storage, .. } => Some(storage[0]),
            _ => None,
        };
        match self
            .shadows
            .and_then(|shadows| shadows.draw_buffer(tile, resident, static_seed))
        {
            Some(draw) => IndexedCamera::Direct {
                instances: draw.instances,
                basis: draw.basis,
                ranges: draw
                    .groups
                    .map_or(IndexedInstanceRanges::Full(draw.count), |groups| {
                        IndexedInstanceRanges::Groups(self.mesh_layout.unwrap(), groups)
                    }),
            },
            None => IndexedCamera::Empty,
        }
    }
}

impl Visibility {
    pub(crate) fn direct_visible_ids(&self) -> &[u32] {
        self.direct
            .as_ref()
            .map_or(&[], |batch| &batch.source_slots)
    }

    pub(crate) fn indexed_geometry<'a>(
        &'a self,
        frame: Frame<'_>,
        textures: &'a Textures,
        gpu: bool,
    ) -> IndexedGeometry<'a> {
        IndexedGeometry {
            mesh: self.geometry(frame.visibility.unwrap()),
            mesh_layout: self.mesh.as_ref().map(|(mesh, _)| mesh),
            camera: self.indexed_camera(frame, gpu),
            shadows: has_solid_ranges(frame.draws).then_some(&self.shadows),
            blend: self.blend.draws(),
            textures,
        }
    }

    pub(crate) fn indexed_camera(&self, frame: Frame<'_>, gpu: bool) -> IndexedCamera<'_> {
        if !has_solid_ranges(frame.draws) {
            return IndexedCamera::Empty;
        }
        if gpu {
            let culler = self.culler.as_ref().unwrap();
            let (_, storage) = culler.draw_buffers();
            let (arguments, ranges) = culler.material_indirect(frame.draws.len());
            IndexedCamera::Indirect {
                storage,
                arguments,
                ranges,
            }
        } else {
            let direct = self.direct.as_ref().unwrap();
            if direct.visible.is_empty() {
                IndexedCamera::Empty
            } else {
                let mesh = self.mesh.as_ref().map(|(mesh, _)| mesh);
                let ranges = if let Some((mesh, groups)) = mesh.zip(direct.groups.as_ref()) {
                    IndexedInstanceRanges::Groups(mesh, groups)
                } else if let Some((mesh, tiers)) = mesh.zip(direct.tiers.as_ref()) {
                    IndexedInstanceRanges::Lods(mesh, tiers)
                } else {
                    IndexedInstanceRanges::Full(direct.visible.len() as u32)
                };
                IndexedCamera::Direct {
                    instances: direct.instances.as_ref().unwrap(),
                    basis: direct.basis.get(),
                    ranges,
                }
            }
        }
    }
}
