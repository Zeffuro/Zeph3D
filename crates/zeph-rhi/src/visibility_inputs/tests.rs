use super::*;

#[test]
fn frustum_pass_resolves_translated_candidates_before_draw_and_shadows() {
    for source in [BufferUpdate::Upload, BufferUpdate::Resident] {
        let mut shadows = IndexedShadowInputs::default();
        shadows.record_full(0);
        shadows.full = FullShadowBuffer::Candidates;
        let inputs = IndexedFrameInputs {
            camera: VisibilityInputs::TranslatedIndirect {
                source,
                index_count_uploaded: false,
                ranges: BufferUpdate::Resident,
            },
            shadows,
            ..Default::default()
        };
        let mut graph = RenderGraph::default();
        let mut uploads = Vec::new();
        let resources = inputs.attach(&mut graph, &mut uploads);
        graph.add_pass("upload", &[], &uploads);
        resources.cull(&mut graph).unwrap();
        let depth = graph.import_resource("depth", ResourceKind::DepthTexture, None);
        let mut reads = Vec::new();
        resources.shadow_reads(&mut reads, false);
        graph.add_pass("shadow", &reads, &[(depth, Usage::DepthAttachment)]);
        let color = graph.import_resource("color", ResourceKind::ColorTexture, None);
        let mut reads = vec![(depth, Usage::Sampled)];
        resources.reads(&mut reads, true);
        graph.add_pass("draw", &reads, &[(color, Usage::ColorAttachment)]);
        let plan = graph.compile(color).unwrap();
        let [upload, cull, shadow, draw] = plan.passes() else {
            panic!("expected uploads and translated candidates before their consumers");
        };
        let candidates = resources.instances.unwrap().0;
        assert!(!upload.writes().contains(&(candidates, Usage::Upload)));
        assert!(cull.writes().contains(&(candidates, Usage::StorageWrite)));
        assert!(shadow.reads().contains(&(candidates, Usage::Vertex)));
        assert!(draw.reads().contains(&(candidates, Usage::StorageRead)));
        for (name, written) in [
            ("base visibility instances", source == BufferUpdate::Upload),
            (
                "visibility translation signs",
                source == BufferUpdate::Upload,
            ),
            ("visibility translation command", true),
        ] {
            let &(id, _) = cull
                .reads()
                .iter()
                .find(|&&(id, _)| plan.resource(id).unwrap().name() == name)
                .unwrap();
            assert_eq!(upload.writes().contains(&(id, Usage::Upload)), written);
        }
    }
}

#[test]
fn shadow_groups_share_candidates_and_keep_unchanged_tiles_resident() {
    let mut shadows = IndexedShadowInputs::default();
    shadows.record_full(0);
    shadows.record_full(2);
    shadows.record_compact(1, false);
    shadows.record_compact(4, true);
    shadows.full = FullShadowBuffer::Candidates;
    let inputs = IndexedFrameInputs {
        camera: VisibilityInputs::Indirect {
            instances: BufferUpdate::Upload,
            index_count_uploaded: false,
            ranges: BufferUpdate::None,
        },
        blend: BufferUpdate::Resident,
        shadows,
        ..Default::default()
    };
    let mut graph = RenderGraph::default();
    let mut uploads = Vec::new();
    let resources = inputs.attach(&mut graph, &mut uploads);
    graph.add_pass("upload", &[], &uploads);
    resources.cull(&mut graph).unwrap();
    let output = graph.import_resource("depth", ResourceKind::DepthTexture, None);
    for (name, local) in [("sun", false), ("local", true)] {
        let mut reads = Vec::new();
        resources.shadow_reads(&mut reads, local);
        graph.add_pass(name, &reads, &[(output, Usage::DepthAttachment)]);
    }
    let plan = graph.compile(output).unwrap();
    let [upload, cull, sun, local] = plan.passes() else {
        panic!("expected the two shadow passes after visibility");
    };
    let candidates = resources.instances.unwrap().0;
    assert!(cull.reads().contains(&(candidates, Usage::StorageRead)));
    assert!(sun.reads().contains(&(candidates, Usage::Vertex)));
    assert!(local.reads().contains(&(candidates, Usage::Vertex)));
    for (pass, name, written) in [
        (sun, "resident compacted sun casters", false),
        (local, "updated compacted local casters", true),
    ] {
        let &(id, _) = pass
            .reads()
            .iter()
            .find(|&&(id, _)| id != candidates)
            .unwrap();
        assert_eq!(plan.resource(id).unwrap().name(), name);
        assert_eq!(upload.writes().contains(&(id, Usage::Upload)), written);
    }
}

#[test]
fn empty_indirect_batch_clears_the_count_without_reading_candidates() {
    let mut graph = RenderGraph::default();
    let mut writes = Vec::new();
    let inputs = VisibilityInputs::Indirect {
        instances: BufferUpdate::None,
        index_count_uploaded: false,
        ranges: BufferUpdate::None,
    }
    .attach(&mut graph, &mut writes);
    graph.add_pass("upload", &[], &writes);
    inputs.cull(&mut graph).unwrap();
    let color = graph.import_resource("color", ResourceKind::ColorTexture, None);
    let mut reads = Vec::new();
    inputs.reads(&mut reads, true);
    graph.add_pass("draw", &reads, &[(color, Usage::ColorAttachment)]);
    let compiled = graph.compile(color).unwrap();
    let [_, clear, draw] = compiled.passes() else {
        panic!("expected upload, count reset, and draw");
    };
    assert!(clear.reads().is_empty());
    let [(id, Usage::TransferDestination)] = clear.writes() else {
        panic!("empty cull must only clear the instance count");
    };
    assert!(draw.reads().contains(&(*id, Usage::Indirect)));
}
