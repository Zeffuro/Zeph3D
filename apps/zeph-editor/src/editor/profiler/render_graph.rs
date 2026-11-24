use anyhow::Result;
use eframe::egui;
use serde::Serialize;
use serde_json::Value;
use zeph_rhi::graph::{CompiledGraph, ResourceId, ResourceKind, Usage};

use super::{Profiler, Sample};

#[derive(Serialize)]
struct Snapshot<'a> {
    sample: u64,
    scene: &'a str,
    tick: u32,
    output: usize,
    resources: Vec<Resource<'a>>,
    passes: Vec<Pass<'a>>,
}

#[derive(Serialize)]
struct Resource<'a> {
    name: &'a str,
    kind: &'static str,
    initial_usage: Option<&'static str>,
    transient_lifetime: Option<Lifetime>,
}

#[derive(Serialize)]
struct Lifetime {
    first_pass: usize,
    last_pass: usize,
}

#[derive(Serialize)]
struct Pass<'a> {
    name: &'a str,
    reads: Vec<Access>,
    writes: Vec<Access>,
    transitions: Vec<Transition>,
}

#[derive(Serialize)]
struct Access {
    resource: usize,
    usage: &'static str,
}

#[derive(Serialize)]
struct Transition {
    resource: usize,
    before: Option<&'static str>,
    after: &'static str,
}

impl Profiler {
    pub(in crate::editor) fn inspect_render_graph(&self, id: Option<u64>) -> Result<Value> {
        let sample = match id {
            Some(id) => self.samples.iter().rev().find(|sample| sample.id == id),
            None => self.samples.back(),
        };
        let plan = sample.and_then(|sample| sample.graph.map(|graph| snapshot(sample, graph)));
        Ok(serde_json::to_value(plan)?)
    }

    pub(super) fn show_render_graph(&self, ui: &mut egui::Ui) {
        ui.collapsing("Render Graph", |ui| {
            let Some(sample) = self.samples.back() else {
                ui.weak("Capture a viewport frame to inspect its graph.");
                return;
            };
            let Some(graph) = sample.graph else {
                ui.weak("Render graph unavailable for this sample.");
                return;
            };
            ui.label(format!(
                "{} · Tick {} · Sample {}",
                sample.scene, sample.tick, sample.id
            ));
            if let Some(output) = graph.resource(graph.output()) {
                ui.label(format!("Graph output  {}", output.name()));
            }
            for (index, pass) in graph.passes().iter().enumerate() {
                egui::CollapsingHeader::new(format!("{index} · {}", pass.name()))
                    .id_salt(("graph-pass", index, pass.name()))
                    .show(ui, |ui| {
                        access_rows(ui, graph, "Reads", pass.reads());
                        access_rows(ui, graph, "Writes", pass.writes());
                        if !pass.transitions().is_empty() {
                            ui.strong("Transitions");
                            for transition in pass.transitions() {
                                let before = transition.before.map_or("undefined", usage_name);
                                ui.monospace(format!(
                                    "{}  {} → {}",
                                    resource_name(graph, transition.resource),
                                    before,
                                    usage_name(transition.after)
                                ));
                            }
                        }
                    });
            }
            ui.collapsing("Resource lifetimes", |ui| {
                for resource in graph.resources() {
                    let lifetime = graph
                        .transient_lifetimes()
                        .iter()
                        .find(|life| life.resource == resource.id());
                    let detail = lifetime.map_or_else(
                        || "external".to_owned(),
                        |life| format!("passes {}–{}", life.first_pass_index, life.last_pass_index),
                    );
                    ui.label(format!("{} · {detail}", resource.name()));
                }
            });
        });
    }
}

fn snapshot<'a>(sample: &'a Sample, graph: &'a CompiledGraph) -> Snapshot<'a> {
    let resources: Vec<_> = graph.resources().collect();
    let id = |resource| {
        resources
            .iter()
            .position(|entry| entry.id() == resource)
            .expect("compiled resource")
    };
    let accesses = |entries: &[(ResourceId, Usage)]| {
        entries
            .iter()
            .map(|&(resource, usage)| Access {
                resource: id(resource),
                usage: usage_name(usage),
            })
            .collect()
    };
    Snapshot {
        sample: sample.id,
        scene: &sample.scene,
        tick: sample.tick,
        output: id(graph.output()),
        resources: resources
            .iter()
            .map(|resource| Resource {
                name: resource.name(),
                kind: resource_kind(resource.kind()),
                initial_usage: resource.initial_usage().map(usage_name),
                transient_lifetime: graph
                    .transient_lifetimes()
                    .iter()
                    .find(|life| life.resource == resource.id())
                    .map(|life| Lifetime {
                        first_pass: life.first_pass_index,
                        last_pass: life.last_pass_index,
                    }),
            })
            .collect(),
        passes: graph
            .passes()
            .iter()
            .map(|pass| Pass {
                name: pass.name(),
                reads: accesses(pass.reads()),
                writes: accesses(pass.writes()),
                transitions: pass
                    .transitions()
                    .iter()
                    .map(|transition| Transition {
                        resource: id(transition.resource),
                        before: transition.before.map(usage_name),
                        after: usage_name(transition.after),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn resource_name(graph: &CompiledGraph, id: ResourceId) -> &str {
    graph.resource(id).expect("compiled resource").name()
}

fn access_rows(
    ui: &mut egui::Ui,
    graph: &CompiledGraph,
    title: &str,
    accesses: &[(ResourceId, Usage)],
) {
    if !accesses.is_empty() {
        ui.strong(title);
        for &(id, usage) in accesses {
            ui.monospace(format!(
                "{}  {}",
                resource_name(graph, id),
                usage_name(usage)
            ));
        }
    }
}

fn resource_kind(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Surface => "surface",
        ResourceKind::ColorTexture => "color_texture",
        ResourceKind::DepthTexture => "depth_texture",
        ResourceKind::Buffer => "buffer",
    }
}

fn usage_name(usage: Usage) -> &'static str {
    match usage {
        Usage::ColorAttachment => "color_attachment",
        Usage::ResolveDestination => "resolve_destination",
        Usage::DepthAttachment => "depth_attachment",
        Usage::DepthTest => "depth_test",
        Usage::Sampled => "sampled",
        Usage::Vertex => "vertex",
        Usage::Index => "index",
        Usage::Uniform => "uniform",
        Usage::StorageRead => "storage_read",
        Usage::StorageWrite => "storage_write",
        Usage::Upload => "upload",
        Usage::Indirect => "indirect",
        Usage::TransferSource => "transfer_source",
        Usage::TransferDestination => "transfer_destination",
        Usage::Present => "present",
    }
}
