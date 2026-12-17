use std::{collections::HashMap, ops::Range};

use super::{
    AuthoredIndexed, Geometry, Group, MAX_AUTHORED_DRAW_COUNT, MaterialKey, Result, Shape,
    SurfaceKind, SurfaceMaterial, SurfaceRange, Vec3, ensure,
};
use crate::{Project, presenter::source_id};

pub(in crate::presenter) enum GeometryReuse<'a> {
    Discard,
    BatchRigid(crate::RigidBatching),
    Retain(Option<&'a AuthoredIndexed>),
}

pub(super) type GroupKey = (Shape, [u32; 9]);

pub(super) struct Bake {
    project: u64,
    source_mesh_coordinates: bool,
    pub(super) groups: HashMap<GroupKey, BakedGroup>,
    pub(super) material_keys: Vec<MaterialKey>,
}

pub(super) struct BakedGroup {
    pub(super) center: Vec3,
    pub(super) half_size: f32,
    pub(super) vertices: Range<usize>,
    pub(super) draws: Range<usize>,
}

impl<'a> GeometryReuse<'a> {
    pub(super) fn prepare(
        self,
        project: &Project,
        source_mesh_coordinates: bool,
    ) -> (Option<&'a AuthoredIndexed>, Option<Bake>) {
        let Self::Retain(previous) = self else {
            return (None, None);
        };
        let project = source_id(&project.motion_source);
        let previous = previous.filter(|batch| {
            batch
                .bake
                .as_ref()
                .is_some_and(|bake| bake.matches(project, source_mesh_coordinates))
        });
        (
            previous,
            Some(Bake {
                project,
                source_mesh_coordinates,
                groups: HashMap::new(),
                material_keys: Vec::new(),
            }),
        )
    }
}

impl Bake {
    pub(super) fn matches(&self, project: u64, source_mesh_coordinates: bool) -> bool {
        self.project == project && self.source_mesh_coordinates == source_mesh_coordinates
    }

    pub(super) fn record(
        &mut self,
        key: GroupKey,
        (vertex_start, draw_start): (usize, usize),
        builder: &Geometry<'_>,
        group: &Group,
    ) {
        self.groups.insert(
            key,
            BakedGroup {
                center: group.center,
                half_size: group.half_size,
                vertices: vertex_start..builder.vertices.len(),
                draws: draw_start..builder.ranges.len(),
            },
        );
    }
}

impl Geometry<'_> {
    pub(super) fn append_reused(
        &mut self,
        previous: &AuthoredIndexed,
        key: GroupKey,
        authored: &[SurfaceMaterial],
    ) -> Result<Option<Group>> {
        let bake = previous.bake.as_ref().expect("checked previous bake");
        let Some(group) = bake.groups.get(&key) else {
            return Ok(None);
        };
        let draws = &previous.ranges[group.draws.clone()];
        if !draws.iter().all(|draw| {
            let material = draw.kind.material();
            match bake.material_keys[material] {
                MaterialKey::Authored(slot) => authored.get(slot as usize).is_some_and(|current| {
                    let saved = &previous.materials[material];
                    current.definition == saved.definition
                        && current.authored_id == saved.authored_id
                }),
                _ => true,
            }
        }) {
            return Ok(None);
        }

        ensure!(
            self.ranges.len() + draws.len() <= MAX_AUTHORED_DRAW_COUNT,
            "too many authored indexed draws"
        );
        let vertex_start = self.vertices.len() as u32;
        let index_start = self.indices.len();
        self.vertices
            .append_from_mesh(&previous.mesh, group.vertices.clone())?;
        let source = previous.mesh.wide_indices().expect("authored indices");
        let old_start = draws.first().unwrap().start as usize;
        let old_end = draws.last().unwrap().end as usize;
        self.indices.append_reused(
            &source[old_start..old_end],
            vertex_start,
            group.vertices.start as u32,
        )?;
        let mut counts = Vec::with_capacity(draws.len());
        let mut start = index_start as u32;
        for draw in draws {
            let count = draw.end - draw.start;
            let prior_material = draw.kind.material();
            let material = self.material(bake.material_keys[prior_material], || {
                previous.materials[prior_material].clone()
            });
            self.ranges.push(SurfaceRange {
                start,
                end: start + count,
                kind: SurfaceKind::Material(material),
                ..*draw
            });
            counts.push(count);
            start += count;
        }
        self.draw_groups.push(counts);
        Ok(Some(Group {
            center: group.center,
            half_size: group.half_size,
            indices: index_start..self.indices.len(),
            instances: Vec::new(),
            wind: Vec::new(),
            distances: Vec::new(),
        }))
    }
}
