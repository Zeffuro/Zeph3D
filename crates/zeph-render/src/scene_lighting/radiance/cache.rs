use std::{collections::HashSet, sync::Arc};

use anyhow::Result;
use zeph_asset::{AssetId, Texture};
use zeph_rhi::{
    AlphaMode, LightingVertex, MaterialDetailVertex, MaterialUvVertex, ResidentVisibilityInstances,
    Vertex, VisibilityMesh,
    radiance_3d::{IndexedSurface, Plan},
};

use crate::{Project, material_library::SurfaceMaterial, presenter::SurfaceRange};

use super::{
    super::{LightingMesh, PreparedLighting},
    TransportImages,
};

pub(in crate::scene_lighting) enum Cache {
    Indexed {
        mesh: VisibilityMesh,
        instances: ResidentVisibilityInstances,
        input: SceneInput,
    },
    Streamed {
        data: StreamedInputs,
        input: SceneInput,
    },
}

pub(in crate::scene_lighting) struct StreamedInputs {
    vertices: Vec<Vertex>,
    details: Vec<MaterialDetailVertex>,
    uvs: Vec<MaterialUvVertex>,
}

impl StreamedInputs {
    fn new(mesh: &LightingMesh) -> Self {
        Self {
            vertices: mesh.vertices.clone(),
            details: mesh.details.clone(),
            uvs: mesh.uvs.clone(),
        }
    }

    fn matches(&self, mesh: &LightingMesh) -> bool {
        self.vertices == mesh.vertices && self.details == mesh.details && self.uvs == mesh.uvs
    }
}

pub(in crate::scene_lighting) struct SceneInput {
    flat: Vec<LightingVertex>,
    materials: Vec<SurfaceMaterial>,
    ranges: Vec<SurfaceRange>,
    textures: Vec<(AssetId, Texture)>,
}

impl SceneInput {
    fn new(
        project: &Project,
        flat: &[LightingVertex],
        materials: &[SurfaceMaterial],
        ranges: &[SurfaceRange],
    ) -> Self {
        Self {
            flat: flat.to_vec(),
            materials: materials.to_vec(),
            ranges: ranges.to_vec(),
            textures: materials
                .iter()
                .flat_map(|surface| surface.definition.texture_ids())
                .collect::<HashSet<_>>()
                .into_iter()
                .filter_map(|id| Some((id.clone(), project.textures.get(id)?.clone())))
                .collect(),
        }
    }

    fn matches(
        &self,
        project: &Project,
        flat: &[LightingVertex],
        materials: &[SurfaceMaterial],
        ranges: &[SurfaceRange],
    ) -> bool {
        self.flat == flat
            && self.materials == materials
            && self.ranges == ranges
            && self
                .textures
                .iter()
                .all(|(id, texture)| project.textures.get(id) == Some(texture))
    }
}

impl PreparedLighting {
    pub(crate) fn refresh_indexed_radiance(
        &mut self,
        project: &Project,
        mesh: &VisibilityMesh,
        instances: &ResidentVisibilityInstances,
        (materials, ranges): (&[SurfaceMaterial], &[SurfaceRange]),
    ) -> Result<()> {
        let Some(settings) = self.radiance_settings else {
            return Ok(());
        };
        if let Some(Cache::Indexed {
            mesh: prior,
            instances: resident,
            input,
        }) = &self.radiance_cache
            && prior.same_allocation(mesh)
            && resident.same_allocation(instances)
            && input.matches(project, &self.vertices, materials, ranges)
        {
            return Ok(());
        }
        let use_solid = ranges.iter().all(|range| {
            range.indexed_solid
                || materials[range.kind.material()].definition.alpha_mode != AlphaMode::Opaque
        });
        let mut textures = TransportImages::default();
        let surfaces = ranges
            .iter()
            .map(|range| {
                let surface = &materials[range.kind.material()];
                let (mask, emissive) = textures.material(project, surface)?;
                Ok(IndexedSurface {
                    indices: range.start..range.end,
                    alpha: surface.definition.alpha_mode,
                    solid: use_solid && range.indexed_solid,
                    mask,
                    emissive,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.radiance_3d = Plan::from_indexed_mesh(
            &self.vertices,
            mesh,
            instances,
            &surfaces,
            &textures.images(),
            settings.rays_per_receiver,
        )?
        .map(Arc::new);
        self.radiance_cache = Some(Cache::Indexed {
            mesh: mesh.clone(),
            instances: instances.clone(),
            input: SceneInput::new(project, &self.vertices, materials, ranges),
        });
        Ok(())
    }

    pub(crate) fn refresh_streamed_radiance(&mut self, project: &Project) -> Result<()> {
        let Some(settings) = self.radiance_settings else {
            return Ok(());
        };
        let mesh = &self.material_mesh;
        if let Some(Cache::Streamed { data, input }) = &self.radiance_cache
            && data.matches(mesh)
            && input.matches(project, &self.vertices, &mesh.materials, &mesh.ranges)
        {
            return Ok(());
        }
        self.radiance_3d = settings.prepare(project, &self.vertices, mesh)?;
        self.radiance_cache = Some(Cache::Streamed {
            data: StreamedInputs::new(mesh),
            input: SceneInput::new(project, &self.vertices, &mesh.materials, &mesh.ranges),
        });
        Ok(())
    }
}
