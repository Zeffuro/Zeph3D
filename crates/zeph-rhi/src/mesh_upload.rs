use std::sync::OnceLock;

use anyhow::{Context, Result, ensure};
use zeph_render_graph::{CompiledGraph, PassId, RenderGraph, ResourceKind, Transition, Usage};

#[derive(Clone, Copy)]
pub struct MeshUploadLayout {
    vertex_bytes: usize,
    index_bytes: usize,
    allocation_bytes: usize,
}

impl MeshUploadLayout {
    pub fn new(vertex_bytes: usize, index_bytes: usize) -> Result<Self> {
        ensure!(
            vertex_bytes != 0 && vertex_bytes.is_multiple_of(4),
            "invalid vertex upload size"
        );
        ensure!(
            index_bytes != 0 && index_bytes.is_multiple_of(2),
            "invalid u16 index upload size"
        );
        let allocation_bytes = vertex_bytes
            .checked_add(index_bytes)
            .and_then(|bytes| bytes.checked_next_multiple_of(4))
            .context("mesh upload size overflow")?;
        Ok(Self {
            vertex_bytes,
            index_bytes,
            allocation_bytes,
        })
    }

    pub fn vertex_bytes(self) -> usize {
        self.vertex_bytes
    }

    pub fn index_bytes(self) -> usize {
        self.index_bytes
    }

    pub fn allocation_bytes(self) -> usize {
        self.allocation_bytes
    }

    pub fn padding_bytes(self) -> usize {
        self.allocation_bytes - self.vertex_bytes - self.index_bytes
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MeshUploadStage {
    Copy,
    Fetch,
}

pub struct MeshUploadPlan {
    graph: CompiledGraph,
    copy: PassId,
}

pub fn mesh_upload_plan() -> &'static MeshUploadPlan {
    static PLAN: OnceLock<MeshUploadPlan> = OnceLock::new();
    PLAN.get_or_init(|| {
        let mut graph = RenderGraph::default();
        let staging = graph.import_resource(
            "indexed mesh staging",
            ResourceKind::Buffer,
            Some(Usage::TransferSource),
        );
        // Vertices and indices are disjoint regions of one native allocation.
        let vertices = graph.import_resource("mesh vertices", ResourceKind::Buffer, None);
        let indices = graph.import_resource("mesh indices", ResourceKind::Buffer, None);
        let copy = graph.add_pass(
            "copy indexed mesh",
            &[(staging, Usage::TransferSource)],
            &[
                (vertices, Usage::TransferDestination),
                (indices, Usage::TransferDestination),
            ],
        );
        graph.add_pass(
            "prepare indexed mesh fetch",
            &[(vertices, Usage::Vertex), (indices, Usage::Index)],
            &[],
        );
        MeshUploadPlan {
            graph: graph
                .compile(vertices)
                .expect("valid indexed mesh upload graph"),
            copy,
        }
    })
}

impl MeshUploadPlan {
    pub fn graph(&self) -> &CompiledGraph {
        &self.graph
    }

    pub fn steps(&self) -> impl Iterator<Item = (MeshUploadStage, &[Transition])> {
        self.graph.passes().iter().map(|pass| {
            let stage = if pass.id() == self.copy {
                MeshUploadStage::Copy
            } else {
                MeshUploadStage::Fetch
            };
            (stage, pass.transitions())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_upload_pads_a_single_triangle_and_checks_bounds() -> Result<()> {
        let layout = MeshUploadLayout::new(48, 6)?;
        assert_eq!(layout.vertex_bytes(), 48);
        assert_eq!(layout.index_bytes(), 6);
        assert_eq!(layout.padding_bytes(), 2);
        assert_eq!(layout.allocation_bytes(), 56);
        assert_eq!(MeshUploadLayout::new(48, 12)?.padding_bytes(), 0);
        for (vertices, indices) in [(0, 6), (2, 6), (48, 0), (48, 3), (usize::MAX - 3, 6)] {
            assert!(MeshUploadLayout::new(vertices, indices).is_err());
        }
        Ok(())
    }

    #[test]
    fn indexed_fetch_depends_on_complete_vertex_and_index_writes() {
        let plan = mesh_upload_plan();
        let [copy, fetch] = plan.graph().passes() else {
            panic!("expected a copy and fetch handoff")
        };
        let [(staging, Usage::TransferSource)] = copy.reads() else {
            panic!("expected one staging allocation")
        };
        assert_eq!(
            plan.graph().resource(*staging).unwrap().initial_usage(),
            Some(Usage::TransferSource)
        );
        let [
            (vertex, Usage::TransferDestination),
            (index, Usage::TransferDestination),
        ] = copy.writes()
        else {
            panic!("expected two initialized mesh regions")
        };
        assert_eq!(
            fetch.reads(),
            &[(*vertex, Usage::Vertex), (*index, Usage::Index)]
        );
        assert_eq!(
            plan.graph().resource(*vertex).unwrap().initial_usage(),
            None
        );
        assert_eq!(plan.graph().resource(*index).unwrap().initial_usage(), None);
        let steps: Vec<_> = plan.steps().collect();
        assert_eq!(steps[0].0, MeshUploadStage::Copy);
        assert_eq!(steps[1].0, MeshUploadStage::Fetch);
        for (transition, (resource, after)) in steps[1].1.iter().zip(fetch.reads()) {
            assert_eq!(transition.resource, *resource);
            assert_eq!(transition.before, Some(Usage::TransferDestination));
            assert_eq!(transition.after, *after);
        }
        assert_eq!(steps[1].1.len(), 2);
    }
}
