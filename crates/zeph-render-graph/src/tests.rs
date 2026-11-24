use super::*;

fn error(graph: &RenderGraph, output: ResourceId, expected: &str) {
    let message = graph.compile(output).unwrap_err().to_string();
    assert!(message.contains(expected), "{message:?}");
}

#[test]
fn compiled_metadata_keeps_unchanged_reads_with_their_names_and_lifetimes() {
    let mut graph = RenderGraph::default();
    let input = graph.import_resource("input", ResourceKind::Buffer, Some(Usage::Uniform));
    let scratch = graph.transient_resource("scratch", ResourceKind::Buffer);
    let unused = graph.transient_resource("unused", ResourceKind::Buffer);
    let output = graph.import_resource("color", ResourceKind::ColorTexture, None);
    graph.add_pass(
        "compute",
        &[(input, Usage::Uniform)],
        &[(scratch, Usage::StorageWrite)],
    );
    graph.add_pass(
        "draw",
        &[(input, Usage::Uniform), (scratch, Usage::StorageRead)],
        &[(output, Usage::ColorAttachment)],
    );
    let compiled = graph.compile(output).unwrap();
    let [first, second] = compiled.passes() else {
        panic!("expected a compute and draw pass")
    };
    assert_eq!(first.reads(), &[(input, Usage::Uniform)]);
    assert_eq!(
        second.reads(),
        &[(input, Usage::Uniform), (scratch, Usage::StorageRead)]
    );
    assert!(
        second
            .transitions()
            .iter()
            .all(|transition| transition.resource != input)
    );
    let input = compiled.resource(input).unwrap();
    assert_eq!(input.name(), "input");
    assert_eq!(input.kind(), ResourceKind::Buffer);
    assert_eq!(input.initial_usage(), Some(Usage::Uniform));
    assert_eq!(compiled.resources().count(), 3);
    assert!(compiled.resource(unused).is_none());
    assert_eq!(
        compiled.transient_lifetimes(),
        &[TransientLifetime {
            resource: scratch,
            first_pass_index: 0,
            last_pass_index: 1
        }]
    );
    let foreign = RenderGraph::default().transient_resource("foreign", ResourceKind::Buffer);
    assert!(compiled.resource(foreign).is_none());
}

#[test]
fn reversing_any_inferred_hazard_creates_a_cycle() {
    for (first, second) in [
        (Usage::TransferDestination, Usage::Vertex),
        (Usage::TransferDestination, Usage::TransferDestination),
        (Usage::Vertex, Usage::TransferDestination),
    ] {
        let mut graph = RenderGraph::default();
        let buffer = graph.import_resource("mesh", ResourceKind::Buffer, Some(Usage::Vertex));
        let mut add = |name, usage: Usage| {
            let access = [(buffer, usage)];
            if usage.writes() {
                graph.add_pass(name, &[], &access)
            } else {
                graph.add_pass(name, &access, &[])
            }
        };
        let first = add("first", first);
        let second = add("second", second);
        graph.add_dependency(second, first);
        error(&graph, buffer, "dependency cycle: [\"first\", \"second\"]");
    }
}

#[test]
fn later_write_depends_on_every_outstanding_reader() {
    let mut graph = RenderGraph::default();
    let buffer = graph.import_resource("instance data", ResourceKind::Buffer, Some(Usage::Vertex));
    let first = graph.add_pass("model A", &[(buffer, Usage::Vertex)], &[]);
    let second = graph.add_pass("model B", &[(buffer, Usage::Vertex)], &[]);
    let write = graph.add_pass("replace data", &[], &[(buffer, Usage::TransferDestination)]);
    graph.add_dependency(second, first);
    let compiled = graph.compile(buffer).unwrap();
    let ids: Vec<_> = compiled.passes().iter().map(CompiledPass::id).collect();
    assert_eq!(ids, [second, first, write]);

    graph.add_dependency(write, second);
    error(&graph, buffer, "dependency cycle");
}

#[test]
fn rejects_explicit_cycles() {
    let mut graph = RenderGraph::default();
    let buffer = graph.import_resource("mesh", ResourceKind::Buffer, Some(Usage::Vertex));
    let first = graph.add_pass("first", &[], &[]);
    let second = graph.add_pass("second", &[], &[]);
    graph.add_dependency(first, second);
    graph.add_dependency(second, first);
    error(&graph, buffer, "dependency cycle: [\"first\", \"second\"]");
}

#[test]
fn rejects_read_before_write_and_missing_output_initialization() {
    let mut graph = RenderGraph::default();
    let output = graph.transient_resource("output", ResourceKind::ColorTexture);
    error(
        &graph,
        output,
        "output resource \"output\" is never initialized",
    );

    let read = graph.add_pass("read", &[(output, Usage::Sampled)], &[]);
    let write = graph.add_pass("write", &[], &[(output, Usage::ColorAttachment)]);
    graph.add_dependency(write, read);
    error(
        &graph,
        output,
        "reads resource \"output\" before initialization",
    );

    let mut graph = RenderGraph::default();
    let surface = graph.import_resource("surface", ResourceKind::Surface, None);
    graph.add_pass("present", &[(surface, Usage::Present)], &[]);
    error(
        &graph,
        surface,
        "reads resource \"surface\" before initialization",
    );
}

#[test]
fn rejects_incompatible_uses_and_multiple_uses_of_a_resource_in_one_pass() {
    for (reads, usage, expected) in [
        (true, Usage::ColorAttachment, "incompatible read usage"),
        (false, Usage::Sampled, "incompatible write usage"),
        (false, Usage::DepthAttachment, "incompatible write usage"),
        (true, Usage::Vertex, "incompatible read usage"),
    ] {
        let mut graph = RenderGraph::default();
        let image =
            graph.import_resource("image", ResourceKind::ColorTexture, Some(Usage::Sampled));
        let access = [(image, usage)];
        if reads {
            graph.add_pass("invalid", &access, &[]);
        } else {
            graph.add_pass("invalid", &[], &access);
        }
        error(&graph, image, expected);
    }

    let mut graph = RenderGraph::default();
    let image = graph.import_resource("image", ResourceKind::ColorTexture, Some(Usage::Sampled));
    graph.add_pass(
        "conflict",
        &[(image, Usage::Sampled)],
        &[(image, Usage::ColorAttachment)],
    );
    error(&graph, image, "declares resource \"image\" more than once");

    let mut graph = RenderGraph::default();
    let image = graph.import_resource("image", ResourceKind::ColorTexture, Some(Usage::Vertex));
    error(&graph, image, "incompatible initial usage");
}

#[test]
fn surface_output_must_be_imported_and_presented_once_at_end_of_use() {
    let mut graph = RenderGraph::default();
    let surface = graph.transient_resource("surface", ResourceKind::Surface);
    error(
        &graph,
        surface,
        "surface resource \"surface\" must be imported",
    );

    let mut graph = RenderGraph::default();
    let surface = graph.import_resource("surface", ResourceKind::Surface, Some(Usage::Present));
    error(
        &graph,
        surface,
        "surface output \"surface\" requires presentation",
    );
    graph.add_pass("draw", &[], &[(surface, Usage::ColorAttachment)]);
    error(
        &graph,
        surface,
        "surface output \"surface\" requires presentation",
    );
    graph.add_pass("present", &[(surface, Usage::Present)], &[]);
    assert_eq!(
        graph.compile(surface).unwrap().passes()[0].transitions()[0].before,
        Some(Usage::Present)
    );
    graph.add_pass("draw again", &[], &[(surface, Usage::ColorAttachment)]);
    error(
        &graph,
        surface,
        "uses surface \"surface\" after presentation",
    );
}

#[test]
fn handles_from_other_graphs_do_not_bind_to_local_resources_or_passes() {
    let mut other = RenderGraph::default();
    let foreign = other.transient_resource("foreign", ResourceKind::Buffer);
    let foreign_pass = other.add_pass("foreign pass", &[], &[]);

    let mut graph = RenderGraph::default();
    let buffer = graph.import_resource("buffer", ResourceKind::Buffer, Some(Usage::Vertex));
    error(&graph, foreign, "output resource belongs to another graph");
    graph.add_pass("invalid read", &[(foreign, Usage::Vertex)], &[]);
    error(&graph, buffer, "references a resource from another graph");

    let mut graph = RenderGraph::default();
    let buffer = graph.import_resource("buffer", ResourceKind::Buffer, Some(Usage::Vertex));
    let local = graph.add_pass("local pass", &[], &[]);
    graph.add_dependency(foreign_pass, local);
    error(
        &graph,
        buffer,
        "dependency references a pass from another graph",
    );
}

#[derive(Debug, PartialEq, Eq)]
enum Event {
    Barrier(Transition),
    Pass(PassId),
}

#[test]
fn fake_encoder_trace_follows_compiled_order_and_preserves_transient_lifetimes() {
    use Event::{Barrier, Pass};
    use Usage::{ColorAttachment, DepthAttachment, Present, Sampled, TransferDestination, Vertex};

    let mut graph = RenderGraph::default();
    let surface = graph.import_resource("surface", ResourceKind::Surface, None);
    let vertices =
        graph.import_resource("vertices", ResourceKind::Buffer, Some(TransferDestination));
    let depth = graph.transient_resource("depth", ResourceKind::DepthTexture);
    let scratch = graph.transient_resource("scratch", ResourceKind::Buffer);
    graph.transient_resource("unused", ResourceKind::ColorTexture);
    let scene = graph.add_pass(
        "scene",
        &[(vertices, Vertex)],
        &[(surface, ColorAttachment), (depth, DepthAttachment)],
    );
    let resolve = graph.add_pass(
        "resolve",
        &[(depth, Sampled), (vertices, Vertex)],
        &[(surface, ColorAttachment)],
    );
    let present = graph.add_pass("present", &[(surface, Present)], &[]);
    let setup = graph.add_pass("setup", &[], &[(scratch, TransferDestination)]);
    graph.add_dependency(setup, scene);
    graph.add_dependency(setup, scene);
    let independent = graph.add_pass("independent", &[], &[]);

    let barrier = |resource, before, after| {
        Barrier(Transition {
            resource,
            before,
            after,
        })
    };
    let expected = [
        barrier(scratch, None, TransferDestination),
        Pass(setup),
        barrier(vertices, Some(TransferDestination), Vertex),
        barrier(surface, None, ColorAttachment),
        barrier(depth, None, DepthAttachment),
        Pass(scene),
        barrier(depth, Some(DepthAttachment), Sampled),
        barrier(surface, Some(ColorAttachment), ColorAttachment),
        Pass(resolve),
        barrier(surface, Some(ColorAttachment), Present),
        Pass(present),
        Pass(independent),
    ];
    for _ in 0..2 {
        let compiled = graph.compile(surface).unwrap();
        assert_eq!(compiled.output(), surface);
        assert_eq!(compiled.passes()[1].name(), "scene");
        assert_eq!(
            compiled.transient_lifetimes(),
            [
                TransientLifetime {
                    resource: depth,
                    first_pass_index: 1,
                    last_pass_index: 2
                },
                TransientLifetime {
                    resource: scratch,
                    first_pass_index: 0,
                    last_pass_index: 0
                },
            ]
        );
        let mut trace = Vec::new();
        compiled
            .execute(
                &mut trace,
                |trace, transition| {
                    trace.push(Barrier(*transition));
                    Ok::<_, ()>(())
                },
                |trace, pass| {
                    trace.push(Pass(pass.id()));
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(trace, expected);
    }
}

#[test]
fn transient_output_lives_through_graph_completion() {
    let mut graph = RenderGraph::default();
    let output = graph.transient_resource("output", ResourceKind::ColorTexture);
    graph.add_pass("write", &[], &[(output, Usage::ColorAttachment)]);
    graph.add_pass("unrelated", &[], &[]);
    let compiled = graph.compile(output).unwrap();
    assert_eq!(
        compiled.transient_lifetimes(),
        [TransientLifetime {
            resource: output,
            first_pass_index: 0,
            last_pass_index: 1,
        }]
    );
}

#[test]
fn execution_stops_on_transition_and_pass_errors() {
    let mut graph = RenderGraph::default();
    let image = graph.transient_resource("image", ResourceKind::ColorTexture);
    graph.add_pass("write", &[], &[(image, Usage::ColorAttachment)]);
    graph.add_pass("read", &[(image, Usage::Sampled)], &[]);
    let compiled = graph.compile(image).unwrap();
    for fail_transition in [true, false] {
        let mut trace = Vec::new();
        let result = compiled.execute(
            &mut trace,
            |trace, _| {
                trace.push("barrier");
                if fail_transition {
                    Err("barrier failed")
                } else {
                    Ok(())
                }
            },
            |trace, _| {
                trace.push("pass");
                Err("pass failed")
            },
        );
        if fail_transition {
            assert_eq!(result, Err("barrier failed"));
            assert_eq!(trace, ["barrier"]);
        } else {
            assert_eq!(result, Err("pass failed"));
            assert_eq!(trace, ["barrier", "pass"]);
        }
    }
}
