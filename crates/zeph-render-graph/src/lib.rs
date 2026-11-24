mod compile;

use std::{
    error::Error,
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ResourceId {
    graph: u64,
    index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PassId {
    graph: u64,
    index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    Surface,
    ColorTexture,
    DepthTexture,
    Buffer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Usage {
    ColorAttachment,
    ResolveDestination,
    DepthAttachment,
    DepthTest,
    Sampled,
    Vertex,
    Index,
    Uniform,
    StorageRead,
    StorageWrite,
    Upload,
    Indirect,
    TransferSource,
    TransferDestination,
    Present,
}

impl Usage {
    fn writes(self) -> bool {
        matches!(
            self,
            Self::ColorAttachment
                | Self::ResolveDestination
                | Self::DepthAttachment
                | Self::TransferDestination
                | Self::Upload
                | Self::StorageWrite
        )
    }

    fn supports(self, kind: ResourceKind) -> bool {
        use ResourceKind::{Buffer, ColorTexture, DepthTexture, Surface};

        match self {
            Self::ColorAttachment | Self::ResolveDestination => {
                matches!(kind, Surface | ColorTexture)
            }
            Self::DepthAttachment | Self::DepthTest => kind == DepthTexture,
            Self::Sampled => matches!(kind, ColorTexture | DepthTexture),
            Self::StorageWrite => matches!(kind, Buffer | ColorTexture),
            Self::Vertex
            | Self::Index
            | Self::Uniform
            | Self::StorageRead
            | Self::Upload
            | Self::Indirect => kind == Buffer,
            Self::TransferSource | Self::TransferDestination => kind != Surface,
            Self::Present => kind == Surface,
        }
    }
}

#[derive(Debug)]
enum ResourceSource {
    Imported(Option<Usage>),
    Transient,
}

#[derive(Debug)]
struct Resource {
    name: String,
    kind: ResourceKind,
    source: ResourceSource,
}

impl Resource {
    fn initial_usage(&self) -> Option<Usage> {
        match self.source {
            ResourceSource::Imported(usage) => usage,
            ResourceSource::Transient => None,
        }
    }
}

#[derive(Debug)]
struct Pass {
    name: String,
    reads: Vec<(ResourceId, Usage)>,
    writes: Vec<(ResourceId, Usage)>,
}

/// A whole-resource graph for one graphics queue.
#[derive(Debug)]
pub struct RenderGraph {
    id: u64,
    resources: Vec<Resource>,
    passes: Vec<Pass>,
    dependencies: Vec<(PassId, PassId)>,
}

impl Default for RenderGraph {
    fn default() -> Self {
        static NEXT_GRAPH_ID: AtomicU64 = AtomicU64::new(0);

        let id = NEXT_GRAPH_ID
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("render graph IDs exhausted");
        Self {
            id,
            resources: Vec::new(),
            passes: Vec::new(),
            dependencies: Vec::new(),
        }
    }
}

impl RenderGraph {
    /// Imports a resource. An absent initial usage means its contents are undefined.
    pub fn import_resource(
        &mut self,
        name: impl Into<String>,
        kind: ResourceKind,
        initial_usage: Option<Usage>,
    ) -> ResourceId {
        self.add_resource(name.into(), kind, ResourceSource::Imported(initial_usage))
    }

    pub fn transient_resource(
        &mut self,
        name: impl Into<String>,
        kind: ResourceKind,
    ) -> ResourceId {
        self.add_resource(name.into(), kind, ResourceSource::Transient)
    }

    fn add_resource(
        &mut self,
        name: String,
        kind: ResourceKind,
        source: ResourceSource,
    ) -> ResourceId {
        let index = self.resources.len();
        self.resources.push(Resource { name, kind, source });
        ResourceId {
            graph: self.id,
            index,
        }
    }

    /// Read and write hazards follow declaration order. A write defines the entire resource.
    pub fn add_pass(
        &mut self,
        name: impl Into<String>,
        reads: &[(ResourceId, Usage)],
        writes: &[(ResourceId, Usage)],
    ) -> PassId {
        let index = self.passes.len();
        self.passes.push(Pass {
            name: name.into(),
            reads: reads.to_vec(),
            writes: writes.to_vec(),
        });
        PassId {
            graph: self.id,
            index,
        }
    }

    pub fn add_dependency(&mut self, before: PassId, after: PassId) {
        self.dependencies.push((before, after));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    pub resource: ResourceId,
    pub before: Option<Usage>,
    /// Identical usages still require synchronization when an access writes.
    pub after: Usage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransientLifetime {
    pub resource: ResourceId,
    pub first_pass_index: usize,
    /// Inclusive. The selected output stays live through the last pass.
    pub last_pass_index: usize,
}

#[derive(Debug)]
pub struct CompiledPass {
    id: PassId,
    name: String,
    reads: Vec<(ResourceId, Usage)>,
    writes: Vec<(ResourceId, Usage)>,
    transitions: Vec<Transition>,
}

impl CompiledPass {
    pub fn id(&self) -> PassId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn reads(&self) -> &[(ResourceId, Usage)] {
        &self.reads
    }

    pub fn writes(&self) -> &[(ResourceId, Usage)] {
        &self.writes
    }

    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }
}

#[derive(Debug)]
pub struct CompiledResource {
    id: ResourceId,
    name: String,
    kind: ResourceKind,
    initial_usage: Option<Usage>,
}

impl CompiledResource {
    pub fn id(&self) -> ResourceId {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> ResourceKind {
        self.kind
    }

    pub fn initial_usage(&self) -> Option<Usage> {
        self.initial_usage
    }
}

#[derive(Debug)]
pub struct CompiledGraph {
    output: ResourceId,
    passes: Vec<CompiledPass>,
    resources: Vec<Option<CompiledResource>>,
    transient_lifetimes: Vec<TransientLifetime>,
}

impl CompiledGraph {
    pub fn output(&self) -> ResourceId {
        self.output
    }

    pub fn passes(&self) -> &[CompiledPass] {
        &self.passes
    }

    pub fn resources(&self) -> impl Iterator<Item = &CompiledResource> {
        self.resources.iter().flatten()
    }

    pub fn resource(&self, id: ResourceId) -> Option<&CompiledResource> {
        self.resources
            .get(id.index)?
            .as_ref()
            .filter(|resource| resource.id == id)
    }

    pub fn transient_lifetimes(&self) -> &[TransientLifetime] {
        &self.transient_lifetimes
    }

    pub fn execute<C, E>(
        &self,
        context: &mut C,
        mut transition: impl FnMut(&mut C, &Transition) -> Result<(), E>,
        mut pass: impl FnMut(&mut C, &CompiledPass) -> Result<(), E>,
    ) -> Result<(), E> {
        for compiled in &self.passes {
            for planned in compiled.transitions() {
                transition(context, planned)?;
            }
            pass(context, compiled)?;
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct GraphError(String);

impl fmt::Display for GraphError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for GraphError {}

#[cfg(test)]
mod tests;
