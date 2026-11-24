use std::{
    cmp::Reverse,
    collections::{BTreeSet, BinaryHeap, HashSet},
};

use super::{
    CompiledGraph, CompiledPass, CompiledResource, GraphError, PassId, RenderGraph, ResourceId,
    ResourceKind, ResourceSource, TransientLifetime, Transition, Usage,
};

#[derive(Default)]
struct Hazards {
    writer: Option<usize>,
    readers: Vec<usize>,
    presented: bool,
}

impl RenderGraph {
    pub fn compile(&self, output: ResourceId) -> Result<CompiledGraph, GraphError> {
        if output.graph != self.id || output.index >= self.resources.len() {
            return Err(GraphError(
                "output resource belongs to another graph".into(),
            ));
        }
        let dependencies = self.dependencies(output)?;
        let order = self.topological_order(dependencies)?;
        Ok(self.plan(output, order))
    }

    fn dependencies(&self, output: ResourceId) -> Result<Vec<BTreeSet<usize>>, GraphError> {
        for resource in &self.resources {
            if matches!(resource.source, ResourceSource::Transient)
                && resource.kind == ResourceKind::Surface
            {
                return Err(GraphError(format!(
                    "surface resource {:?} must be imported",
                    resource.name
                )));
            }
            if let Some(usage) = resource.initial_usage()
                && !usage.supports(resource.kind)
            {
                return Err(GraphError(format!(
                    "incompatible initial usage {usage:?} for {:?} resource {:?}",
                    resource.kind, resource.name
                )));
            }
        }

        let mut edges = vec![BTreeSet::new(); self.passes.len()];
        for &(before, after) in &self.dependencies {
            if [before, after]
                .iter()
                .any(|id| id.graph != self.id || id.index >= self.passes.len())
            {
                return Err(GraphError(
                    "dependency references a pass from another graph".into(),
                ));
            }
            edges[before.index].insert(after.index);
        }

        let mut hazards = Vec::new();
        hazards.resize_with(self.resources.len(), Hazards::default);
        for (index, pass) in self.passes.iter().enumerate() {
            let mut used = HashSet::with_capacity(pass.reads.len() + pass.writes.len());
            let accesses = pass
                .reads
                .iter()
                .map(|access| (access, false))
                .chain(pass.writes.iter().map(|access| (access, true)));
            for (&(id, usage), writes) in accesses {
                let resource = self
                    .resources
                    .get(id.index)
                    .filter(|_| id.graph == self.id)
                    .ok_or_else(|| {
                        GraphError(format!(
                            "pass {:?} references a resource from another graph",
                            pass.name
                        ))
                    })?;
                if writes != usage.writes() || !usage.supports(resource.kind) {
                    let access = if writes { "write" } else { "read" };
                    return Err(GraphError(format!(
                        "pass {:?} has incompatible {access} usage {usage:?} for {:?} resource {:?}",
                        pass.name, resource.kind, resource.name
                    )));
                }
                if !used.insert(id) {
                    return Err(GraphError(format!(
                        "pass {:?} declares resource {:?} more than once",
                        pass.name, resource.name
                    )));
                }

                let state = &mut hazards[id.index];
                if state.presented {
                    return Err(GraphError(format!(
                        "pass {:?} uses surface {:?} after presentation",
                        pass.name, resource.name
                    )));
                }
                if let Some(writer) = state.writer {
                    edges[writer].insert(index);
                }
                if writes {
                    for reader in state.readers.drain(..) {
                        edges[reader].insert(index);
                    }
                    state.writer = Some(index);
                } else {
                    if state.writer.is_none() && resource.initial_usage().is_none() {
                        return Err(GraphError(format!(
                            "pass {:?} reads resource {:?} before initialization",
                            pass.name, resource.name
                        )));
                    }
                    state.readers.push(index);
                    state.presented = usage == Usage::Present;
                }
            }
        }

        let resource = &self.resources[output.index];
        let state = &hazards[output.index];
        if state.writer.is_none() && resource.initial_usage().is_none() {
            return Err(GraphError(format!(
                "output resource {:?} is never initialized",
                resource.name
            )));
        }
        if resource.kind == ResourceKind::Surface && !state.presented {
            return Err(GraphError(format!(
                "surface output {:?} requires presentation",
                resource.name
            )));
        }
        Ok(edges)
    }

    fn topological_order(&self, edges: Vec<BTreeSet<usize>>) -> Result<Vec<usize>, GraphError> {
        let mut incoming = vec![0; edges.len()];
        for successors in &edges {
            for &successor in successors {
                incoming[successor] += 1;
            }
        }
        let mut ready: BinaryHeap<_> = incoming
            .iter()
            .enumerate()
            .filter_map(|(pass, &count)| (count == 0).then_some(Reverse(pass)))
            .collect();
        let mut order = Vec::with_capacity(edges.len());
        while let Some(Reverse(pass)) = ready.pop() {
            order.push(pass);
            for &successor in &edges[pass] {
                incoming[successor] -= 1;
                if incoming[successor] == 0 {
                    ready.push(Reverse(successor));
                }
            }
        }
        if order.len() != edges.len() {
            let blocked = incoming
                .iter()
                .enumerate()
                .filter_map(|(pass, &count)| {
                    (count != 0).then_some(self.passes[pass].name.as_str())
                })
                .collect::<Vec<_>>();
            return Err(GraphError(format!(
                "passes blocked by dependency cycle: {blocked:?}"
            )));
        }
        Ok(order)
    }

    fn plan(&self, output: ResourceId, order: Vec<usize>) -> CompiledGraph {
        let mut usages: Vec<_> = self
            .resources
            .iter()
            .map(|resource| resource.initial_usage())
            .collect();
        let mut lifetimes: Vec<Option<TransientLifetime>> = vec![None; self.resources.len()];
        let mut used = vec![false; self.resources.len()];
        used[output.index] = true;
        let mut passes = Vec::with_capacity(order.len());
        for (pass_index, index) in order.into_iter().enumerate() {
            let pass = &self.passes[index];
            let mut transitions = Vec::new();
            for &(resource, after) in pass.reads.iter().chain(&pass.writes) {
                used[resource.index] = true;
                let before = usages[resource.index].replace(after);
                if before != Some(after) || after.writes() {
                    transitions.push(Transition {
                        resource,
                        before,
                        after,
                    });
                }
                if matches!(
                    self.resources[resource.index].source,
                    ResourceSource::Transient
                ) {
                    let lifetime = lifetimes[resource.index].get_or_insert(TransientLifetime {
                        resource,
                        first_pass_index: pass_index,
                        last_pass_index: pass_index,
                    });
                    lifetime.last_pass_index = pass_index;
                }
            }
            passes.push(CompiledPass {
                id: PassId {
                    graph: self.id,
                    index,
                },
                name: pass.name.clone(),
                reads: pass.reads.clone(),
                writes: pass.writes.clone(),
                transitions,
            });
        }
        if let Some(lifetime) = &mut lifetimes[output.index] {
            lifetime.last_pass_index = passes.len() - 1;
        }
        CompiledGraph {
            output,
            passes,
            resources: self
                .resources
                .iter()
                .zip(used)
                .enumerate()
                .map(|(index, (resource, used))| {
                    used.then(|| CompiledResource {
                        id: ResourceId {
                            graph: self.id,
                            index,
                        },
                        name: resource.name.clone(),
                        kind: resource.kind,
                        initial_usage: resource.initial_usage(),
                    })
                })
                .collect(),
            transient_lifetimes: lifetimes.into_iter().flatten().collect(),
        }
    }
}
