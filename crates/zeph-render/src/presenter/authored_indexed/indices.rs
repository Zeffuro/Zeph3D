use super::{AuthoredVertexStream, MAX_AUTHORED_INDEX_COUNT, Result, VisibilityMesh, reserve};

#[derive(Default)]
pub(super) struct PackedIndices<'a> {
    source: Option<(&'a VisibilityMesh, &'a [u32])>,
    prefix: usize,
    tail: Vec<u32>,
}

impl<'a> PackedIndices<'a> {
    pub(super) fn new(previous: Option<&'a VisibilityMesh>) -> Self {
        Self {
            source: previous.and_then(|mesh| Some((mesh, mesh.wide_indices()?))),
            ..Self::default()
        }
    }

    pub(super) fn len(&self) -> usize {
        self.prefix + self.tail.len()
    }

    pub(super) fn reserve(&mut self, count: usize) -> Result<()> {
        reserve(
            &mut self.tail,
            count,
            MAX_AUTHORED_INDEX_COUNT - self.prefix,
            "authored indexed triangle indices",
        )
    }

    pub(super) fn push(&mut self, index: u32) {
        self.tail.push(index);
    }

    pub(super) fn extend(&mut self, triangle: [u32; 3]) {
        self.tail.extend(triangle);
    }

    pub(super) fn finish_group(&mut self) -> Result<()> {
        if let Some((_, indices)) = self.source {
            if indices.get(self.prefix..self.len()) == Some(self.tail.as_slice()) {
                self.prefix = self.len();
                self.tail.clear();
            } else {
                self.materialize_prefix()?;
            }
        }
        Ok(())
    }

    pub(super) fn matches_rebased(&self, expected: &[u32], offset: u32) -> bool {
        self.source.is_none()
            && expected.len() == self.tail.len()
            && expected
                .iter()
                .zip(&self.tail)
                .all(|(&expected, &index)| index.checked_add(offset) == Some(expected))
    }

    pub(super) fn append_reused(
        &mut self,
        indices: &[u32],
        vertex_start: u32,
        old_vertex_start: u32,
    ) -> Result<()> {
        debug_assert!(self.source.is_none() || self.tail.is_empty());
        if vertex_start == old_vertex_start
            && let Some((_, source)) = self.source
            && let Some(prior) = source.get(self.prefix..self.prefix + indices.len())
            && std::ptr::eq(prior, indices)
        {
            self.prefix += indices.len();
            return Ok(());
        }
        self.materialize_prefix()?;
        self.reserve(indices.len())?;
        if vertex_start == old_vertex_start {
            self.tail.extend_from_slice(indices);
        } else {
            self.tail.extend(
                indices
                    .iter()
                    .map(|&index| vertex_start + (index - old_vertex_start)),
            );
        }
        Ok(())
    }

    pub(super) fn into_mesh(
        mut self,
        vertices: AuthoredVertexStream,
        draw_groups: Vec<Vec<u32>>,
    ) -> Result<VisibilityMesh> {
        if let Some((mesh, indices)) = self.source
            && self.prefix == indices.len()
            && self.tail.is_empty()
        {
            return VisibilityMesh::from_authored_stream_reusing_indices(
                vertices,
                mesh,
                draw_groups,
            );
        }
        self.materialize_prefix()?;
        VisibilityMesh::from_authored_stream(vertices, self.tail, draw_groups)
    }

    // Keep an identical prefix borrowed until the first group changes the packed index layout.
    fn materialize_prefix(&mut self) -> Result<()> {
        if let Some((_, indices)) = self.source.take()
            && self.prefix != 0
        {
            let prefix = std::mem::take(&mut self.prefix);
            let mut merged = Vec::new();
            reserve(
                &mut merged,
                prefix + self.tail.len(),
                MAX_AUTHORED_INDEX_COUNT,
                "authored indexed triangle indices",
            )?;
            merged.extend_from_slice(&indices[..prefix]);
            merged.extend_from_slice(&self.tail);
            self.tail = merged;
        }
        Ok(())
    }
}
