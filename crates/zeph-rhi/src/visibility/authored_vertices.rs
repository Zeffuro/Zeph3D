use std::{
    collections::HashSet,
    ops::Range,
    sync::{Arc, OnceLock, Weak},
};

use anyhow::{Context, Result, ensure};

use super::{
    MAX_AUTHORED_VERTEX_BYTES, MeshData, MeshVertices, VisibilityMaterialVertex as Vertex,
    VisibilityMesh, groups::MAX_AUTHORED_VERTICES,
};

const MAX_RETAINED_VERTEX_RANGES: usize = 32;
const MAX_VERTEX_CHUNKS: usize = 128;

#[derive(Clone, Debug)]
pub(super) struct RetainedVertices {
    source: Weak<MeshData>,
    copies: Vec<AuthoredVertexCopy>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthoredVertexCopy {
    pub source: Range<usize>,
    pub destination: usize,
}

#[derive(Clone, Debug)]
struct Chunk {
    data: Arc<Vec<Vertex>>,
    range: Range<usize>,
    end: usize,
}

impl Chunk {
    fn start(&self) -> usize {
        self.end - self.range.len()
    }

    fn slice(&self) -> &[Vertex] {
        &self.data[self.range.clone()]
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct AuthoredVertices {
    chunks: Vec<Chunk>,
    contiguous: OnceLock<Arc<Vec<Vertex>>>,
}

impl AuthoredVertices {
    pub(super) fn len(&self) -> usize {
        self.chunks.last().map_or(0, |chunk| chunk.end)
    }

    fn append(&mut self, data: Arc<Vec<Vertex>>, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        let end = self.len() + range.len();
        if let Some(last) = self.chunks.last_mut()
            && Arc::ptr_eq(&last.data, &data)
            && last.range.end == range.start
        {
            last.range.end = range.end;
            last.end = end;
        } else {
            self.chunks.push(Chunk { data, range, end });
        }
    }

    fn at(&self, index: usize) -> usize {
        self.chunks.partition_point(|chunk| chunk.end <= index)
    }

    pub(super) fn chunk(&self, index: usize) -> Option<(usize, &[Vertex])> {
        let chunk = self.chunks.get(self.at(index))?;
        Some((chunk.start(), chunk.slice()))
    }

    fn intersecting(
        &self,
        range: Range<usize>,
    ) -> impl Iterator<Item = (usize, &Chunk, Range<usize>)> {
        self.chunks[self.at(range.start)..]
            .iter()
            .take_while(move |chunk| chunk.start() < range.end)
            .map(move |chunk| {
                let start = chunk.start();
                let from = range.start.max(start);
                let to = range.end.min(chunk.end);
                (from, chunk, from - start..to - start)
            })
    }

    pub(super) fn visit<'a>(
        &'a self,
        range: Range<usize>,
        mut visit: impl FnMut(usize, &'a [Vertex]),
    ) -> Option<()> {
        if range.start > range.end || range.end > self.len() {
            return None;
        }
        if !range.is_empty() {
            for (start, chunk, local) in self.intersecting(range) {
                visit(start, &chunk.slice()[local]);
            }
        }
        Some(())
    }

    pub(super) fn as_slice(&self) -> &[Vertex] {
        match self.chunks.as_slice() {
            [] => &[],
            [only] => only.slice(),
            chunks => self.contiguous.get_or_init(|| {
                let mut vertices = Vec::with_capacity(self.len());
                for chunk in chunks {
                    vertices.extend_from_slice(chunk.slice());
                }
                Arc::new(vertices)
            }),
        }
    }

    fn compact_if_needed(&mut self) -> Result<()> {
        let len = self.len();
        let mut distinct = HashSet::new();
        let retained_capacity = self
            .chunks
            .iter()
            .filter(|chunk| distinct.insert(Arc::as_ptr(&chunk.data)))
            .map(|chunk| chunk.data.capacity())
            .sum::<usize>();
        // Partial slices can otherwise keep large dead allocations across edits.
        if self.chunks.len() > MAX_VERTEX_CHUNKS || retained_capacity > len * 2 + 4096 {
            let mut vertices = Vec::new();
            vertices.try_reserve_exact(len)?;
            for chunk in &self.chunks {
                vertices.extend_from_slice(chunk.slice());
            }
            self.chunks.clear();
            self.append(Arc::new(vertices), 0..len);
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct AuthoredVertexStream {
    sealed: AuthoredVertices,
    tail: Vec<Vertex>,
    retained: Option<RetainedVertices>,
}

impl AuthoredVertexStream {
    pub(super) fn from_vertices(tail: Vec<Vertex>) -> Self {
        Self {
            tail,
            ..Default::default()
        }
    }

    pub fn len(&self) -> usize {
        self.sealed.len() + self.tail.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn push(&mut self, vertex: Vertex) -> Result<u32> {
        self.check_append(1)?;
        let remaining = MAX_AUTHORED_VERTICES - self.sealed.len();
        if self.tail.len() == self.tail.capacity() {
            let capacity = self
                .tail
                .capacity()
                .saturating_mul(2)
                .max(64)
                .min(remaining);
            self.tail.try_reserve_exact(capacity - self.tail.len())?;
        }
        let index = self.len() as u32;
        self.tail.push(vertex);
        Ok(index)
    }

    pub fn tail_mut(&mut self, start: usize) -> Result<&mut [Vertex]> {
        let start = start
            .checked_sub(self.sealed.len())
            .context("cannot change validated authored vertices")?;
        self.tail
            .get_mut(start..)
            .context("invalid authored vertex tail")
    }

    /// Copies a complete sealed span into a new tail without adding an upload retention range.
    pub fn copy_sealed_vertices(&mut self, range: Range<usize>) -> Result<()> {
        let chunk = self
            .sealed
            .chunks
            .get(self.sealed.at(range.start))
            .filter(|chunk| chunk.start() == range.start && chunk.end == range.end)
            .context("invalid sealed authored vertex span")?;
        ensure!(self.tail.is_empty(), "authored vertex tail is already open");
        self.check_append(range.len())?;
        let remaining = MAX_AUTHORED_VERTICES - self.sealed.len();
        self.tail
            .try_reserve_exact(chunk.data.capacity().min(remaining))?;
        self.tail.extend_from_slice(chunk.slice());
        Ok(())
    }

    pub fn append_from_mesh(&mut self, mesh: &VisibilityMesh, range: Range<usize>) -> Result<()> {
        ensure!(
            mesh.material_vertex_count()
                .is_some_and(|len| range.start <= range.end && range.end <= len),
            "invalid reused authored vertex range"
        );
        self.check_append(range.len())?;
        self.seal_tail()?;
        if range.is_empty() {
            return Ok(());
        }
        self.retain_range(mesh, range.clone());
        match &mesh.0.vertices {
            MeshVertices::Authored(vertices) => {
                for (_, chunk, local) in vertices.intersecting(range) {
                    let start = chunk.range.start;
                    self.sealed.append(
                        Arc::clone(&chunk.data),
                        start + local.start..start + local.end,
                    );
                }
            }
            MeshVertices::Material(vertices) => {
                let count = range.len();
                self.sealed
                    .append(Arc::new(vertices[range].to_vec()), 0..count);
            }
            MeshVertices::Shaded(_) => unreachable!("checked material vertex range"),
        }
        Ok(())
    }

    /// Keep upload-copy ranges relative to this mesh when appending from multiple meshes.
    pub fn retain_upload_source(&mut self, mesh: &VisibilityMesh) {
        self.retained.get_or_insert_with(|| RetainedVertices {
            source: Arc::downgrade(&mesh.0),
            copies: Vec::new(),
        });
    }

    fn retain_range(&mut self, mesh: &VisibilityMesh, range: Range<usize>) {
        let destination = self.sealed.len();
        self.retain_upload_source(mesh);
        let retained = self.retained.as_mut().expect("upload source set");
        if std::ptr::eq(retained.source.as_ptr(), Arc::as_ptr(&mesh.0)) {
            if let Some(last) = retained.copies.last_mut()
                && last.source.end == range.start
                && last.destination + last.source.len() == destination
            {
                last.source.end = range.end;
            } else if retained.copies.len() < MAX_RETAINED_VERTEX_RANGES {
                retained.copies.push(AuthoredVertexCopy {
                    source: range,
                    destination,
                });
            }
        }
    }

    fn check_append(&self, count: usize) -> Result<()> {
        ensure!(
            self.len().saturating_add(count) <= MAX_AUTHORED_VERTICES,
            "authored indexed vertices exceed the {MAX_AUTHORED_VERTEX_BYTES}-byte limit"
        );
        Ok(())
    }

    fn seal_tail(&mut self) -> Result<()> {
        if !self.tail.is_empty() {
            VisibilityMesh::validate_material_vertices(&self.tail)?;
            let count = self.tail.len();
            self.sealed
                .append(Arc::new(std::mem::take(&mut self.tail)), 0..count);
        }
        Ok(())
    }

    pub(super) fn retains_mesh(&self, mesh: &VisibilityMesh, count: usize) -> bool {
        self.len() == count
            && self.retained.as_ref().is_some_and(|retained| {
                std::ptr::eq(retained.source.as_ptr(), Arc::as_ptr(&mesh.0))
                    && matches!(retained.copies.as_slice(), [copy]
                        if copy.destination == 0 && copy.source == (0..count))
            })
    }

    pub(super) fn finish(mut self) -> Result<(AuthoredVertices, Option<RetainedVertices>)> {
        self.seal_tail()?;
        self.sealed.compact_if_needed()?;
        Ok((self.sealed, self.retained))
    }
}

impl VisibilityMesh {
    /// Check whether two meshes retain the same backing vertices at these slots.
    pub fn shares_material_vertex_span(&self, source: &Self, span: Range<usize>) -> bool {
        let Some(count) = self.material_vertex_count() else {
            return false;
        };
        if span.start >= span.end
            || span.end > count
            || source
                .material_vertex_count()
                .is_none_or(|count| span.end > count)
        {
            return false;
        }
        let mut slot = span.start;
        while slot < span.end {
            let (start, vertices) = self.material_vertex_chunk(slot).expect("checked mesh span");
            let (old_start, old) = source
                .material_vertex_chunk(slot)
                .expect("checked mesh span");
            let vertices = &vertices[slot - start..];
            let old = &old[slot - old_start..];
            if !std::ptr::eq(vertices.as_ptr(), old.as_ptr()) {
                return false;
            }
            slot += vertices.len().min(old.len());
        }
        true
    }

    pub fn authored_vertex_copies(&self, source: &Self) -> Option<&[AuthoredVertexCopy]> {
        let retained = self.0.retained_vertices.as_ref()?;
        std::ptr::eq(retained.source.as_ptr(), Arc::as_ptr(&source.0))
            .then_some(retained.copies.as_slice())
    }
}
