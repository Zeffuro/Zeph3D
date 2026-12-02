use std::{collections::HashMap, ops::Range, sync::Arc};

use zeph_rhi::{
    Draw,
    project_surface::{Parameters, Program, SurfaceDraw, SurfaceKind},
};
use zeph_scene::EntityId;

use crate::{Project, project_shaders::Binding};

#[derive(Default)]
pub(crate) struct Assignments(HashMap<EntityId, Binding>);

pub(super) struct Span {
    vertices: Range<u32>,
    program: Arc<Program>,
    parameters: Parameters,
}

impl Assignments {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn register(&mut self, entity: EntityId, binding: &Binding) {
        self.0.insert(entity, binding.clone());
    }

    pub(super) fn record(
        &self,
        project: &Project,
        entity: EntityId,
        range: Range<usize>,
        spans: &mut Vec<Span>,
    ) {
        if let Some(binding) = self.0.get(&entity)
            && let Some(asset) = project.project_shaders.get(&binding.shader)
        {
            spans.push(Span {
                vertices: range.start as u32..range.end as u32,
                parameters: binding.words(&asset.program),
                program: Arc::clone(&asset.program),
            });
        }
    }
}

pub(super) fn split_draws<'a>(
    draws: &[Draw],
    spans: &'a [Span],
) -> (Vec<Draw>, Vec<SurfaceDraw<'a>>) {
    let mut split = Vec::with_capacity(draws.len() + spans.len());
    let mut surfaces = Vec::with_capacity(spans.len());
    for &draw in draws {
        if SurfaceKind::from_draw(draw).is_none() {
            split.push(draw);
            continue;
        }
        let end = draw.first_vertex + draw.vertex_count;
        let mut start = draw.first_vertex;
        let first = spans.partition_point(|span| span.vertices.end <= start);
        for span in spans[first..]
            .iter()
            .take_while(|span| span.vertices.start < end)
        {
            let custom_start = start.max(span.vertices.start);
            let custom_end = end.min(span.vertices.end);
            push(&mut split, draw, start..custom_start);
            push(&mut split, draw, custom_start..custom_end);
            surfaces.push(SurfaceDraw {
                first_vertex: custom_start,
                program: &span.program,
                parameters: span.parameters,
            });
            start = custom_end;
        }
        push(&mut split, draw, start..end);
    }
    surfaces.sort_unstable_by_key(|surface| surface.first_vertex);
    (split, surfaces)
}

fn push(draws: &mut Vec<Draw>, draw: Draw, vertices: Range<u32>) {
    if !vertices.is_empty() {
        draws.push(Draw {
            first_vertex: vertices.start,
            vertex_count: vertices.end - vertices.start,
            ..draw
        });
    }
}
