use anyhow::{Context, Result, ensure};
use gltf::{Semantic, mesh::util::ReadTexCoords};
use zeph_asset::MeshUvSets;

use crate::preflight::{self, AccessorKind};

pub struct UvSelection {
    primary: Option<u32>,
    additional: Vec<u32>,
    bindings: [u8; 5],
}

impl UvSelection {
    pub fn new(tex_coords: [Option<u32>; 5]) -> Self {
        let primary = tex_coords.into_iter().flatten().next();
        let mut additional = Vec::new();
        let mut bindings = [0; 5];
        for (role, set) in tex_coords.into_iter().enumerate() {
            if let Some(set) = set.filter(|&set| Some(set) != primary) {
                let slot = additional
                    .iter()
                    .position(|&previous| previous == set)
                    .unwrap_or_else(|| {
                        additional.push(set);
                        additional.len() - 1
                    });
                bindings[role] = (slot + 1) as u8;
            }
        }
        Self {
            primary,
            additional,
            bindings,
        }
    }

    pub fn additional_count(&self) -> usize {
        self.additional.len()
    }

    pub fn read<'a, 's>(
        &self,
        primitive: &gltf::Primitive<'_>,
        root: &gltf::json::Root,
        read_tex_coords: impl Fn(u32) -> Option<ReadTexCoords<'s>>,
        vertices: impl ExactSizeIterator<Item = &'a mut [f32; 2]>,
    ) -> Result<Option<MeshUvSets>> {
        let vertex_count = vertices.len();
        let read_uv = |set: u32, required: bool| {
            let accessor = primitive.get(&Semantic::TexCoords(set));
            ensure!(
                accessor.is_some() || !required,
                "glTF material requires TEXCOORD_{set} on this primitive"
            );
            let Some(accessor) = accessor else {
                return Ok(None);
            };
            preflight::bounds(
                root,
                &root.accessors[accessor.index()],
                AccessorKind::TexCoord,
            )
            .with_context(|| format!("invalid glTF TEXCOORD_{set} accessor"))?;
            let coordinates = read_tex_coords(set)
                .with_context(|| format!("glTF TEXCOORD_{set} buffer is unreadable"))?
                .into_f32();
            ensure!(
                coordinates.len() == vertex_count,
                "glTF TEXCOORD_{set} values must match vertex count"
            );
            Ok(Some(coordinates))
        };
        let checked = |uv: [f32; 2]| {
            ensure!(
                uv.iter().all(|coordinate| coordinate.is_finite()),
                "non-finite mesh UV coordinate"
            );
            Ok(uv)
        };
        if let Some(uvs) = read_uv(self.primary.unwrap_or(0), self.primary.is_some())? {
            for (vertex, uv) in vertices.zip(uvs) {
                *vertex = checked(uv)?;
            }
        }
        let additional = self
            .additional
            .iter()
            .map(|&set| {
                let coordinates = read_uv(set, true)?.context("required UV accessor is absent")?;
                coordinates.map(checked).collect::<Result<_>>()
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((!additional.is_empty()).then_some(MeshUvSets {
            bindings: self.bindings,
            additional,
        }))
    }
}
