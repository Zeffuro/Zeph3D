use super::*;

#[test]
fn ascii_surface_resolves_cells_into_the_presented_image() {
    let destination = FrameOutput::AsciiSurface;
    let raster = raster_plan(false, false, destination);
    let lighting =
        crate::lighting_plan(destination, true, true, false, crate::LightingTemporal::Off);
    for graph in [raster.graph(), lighting.graph()] {
        let [.., scene, glyphs, present] = graph.passes() else {
            panic!("expected scene rendering, glyph resolve and present");
        };
        assert_eq!(glyphs.name(), "ASCII glyph resolve");
        let &[(cells, Usage::Sampled), (rows, Usage::Uniform)] = glyphs.reads() else {
            panic!("expected cell color and glyph rows");
        };
        assert_eq!(graph.resource(cells).unwrap().name(), "ASCII cell color");
        assert_eq!(
            graph.resource(rows).unwrap().initial_usage(),
            Some(Usage::Uniform)
        );
        assert!(scene.writes().contains(&(cells, Usage::ColorAttachment)));
        assert_ne!(cells, graph.output());
        assert_eq!(glyphs.writes(), &[(graph.output(), Usage::ColorAttachment)]);
        assert_eq!(present.reads(), &[(graph.output(), Usage::Present)]);
    }
}

#[test]
fn ascii_depth_readback_samples_camera_depth_and_copies_the_glyph_image() {
    let destination = FrameOutput::Readback.ascii(ascii::Source::Depth);
    let raster = raster_plan(false, false, destination);
    let lighting =
        crate::lighting_plan(destination, true, true, false, crate::LightingTemporal::Off);
    for graph in [raster.graph(), lighting.graph()] {
        let [.., glyphs, readback] = graph.passes() else {
            panic!("expected glyph resolve and readback");
        };
        assert_eq!(glyphs.name(), "ASCII glyph resolve");
        let &(depth, Usage::Sampled) = glyphs.reads().last().unwrap() else {
            panic!("expected a sampled depth input");
        };
        assert_eq!(graph.resource(depth).unwrap().name(), "ASCII cell depth");
        assert!(glyphs.transitions().iter().any(|transition| {
            transition.resource == depth
                && transition.before == Some(Usage::DepthAttachment)
                && transition.after == Usage::Sampled
        }));
        let &[(display, Usage::ColorAttachment)] = glyphs.writes() else {
            panic!("expected glyph output");
        };
        assert_eq!(readback.reads(), &[(display, Usage::TransferSource)]);
    }
}

#[test]
fn fxaa_delivers_the_filtered_image_to_present_and_readback() {
    let frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: None,
        radiance_2d: None,
        visibility: None,
    };
    for (destination, final_usage) in [
        (FrameOutput::Surface, Usage::Present),
        (FrameOutput::Readback, Usage::TransferSource),
    ] {
        let plan = raster_plan_with_visibility(
            frame,
            destination,
            IndexedFrameInputs::default(),
            RasterAa::Fxaa,
        );
        let [draw, fxaa, output] = plan.graph().passes() else {
            panic!("expected draw, FXAA and output");
        };
        let source = plan.fxaa_source().unwrap();
        assert!(draw.writes().contains(&(source, Usage::ColorAttachment)));
        assert_eq!(fxaa.reads(), &[(source, Usage::Sampled)]);
        let filtered = fxaa.writes()[0].0;
        assert_ne!(source, filtered);
        assert_eq!(output.reads(), &[(filtered, final_usage)]);
    }
}

#[test]
fn premultiplied_viewport_delivers_display_color_after_raster_and_filtering() {
    let frame = Frame {
        clear: [0.1, 0.2, 0.3, 0.5],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: None,
        radiance_2d: None,
        visibility: None,
    };
    for aa in [RasterAa::Off, RasterAa::Fxaa, RasterAa::Msaa4x] {
        let plan = premultiplied_viewport_plan(frame, IndexedFrameInputs::default(), aa);
        let graph = plan.graph();
        let [.., producer, premultiply] = graph.passes() else {
            panic!("expected straight-alpha color and premultiplication passes");
        };
        assert_eq!(
            producer.name(),
            if aa == RasterAa::Fxaa { "FXAA" } else { "draw" }
        );
        let &[(source, Usage::Sampled)] = premultiply.reads() else {
            panic!("expected one sampled straight-alpha attachment");
        };
        assert_ne!(source, graph.output());
        let write = if aa == RasterAa::Msaa4x {
            Usage::ResolveDestination
        } else {
            Usage::ColorAttachment
        };
        assert!(producer.writes().contains(&(source, write)));
        assert!(premultiply.transitions().contains(&Transition {
            resource: source,
            before: Some(write),
            after: Usage::Sampled,
        }));
        assert_eq!(
            premultiply.writes(),
            &[(graph.output(), Usage::ColorAttachment)]
        );
        assert!(matches!(
            plan.steps().last(),
            Some((RasterStage::Premultiply, _))
        ));
    }
}

#[test]
fn offscreen_draw_transfers_the_color_target_into_readback() {
    let mut steps = offscreen_steps(true, false);
    let Some((OffscreenStage::Draw, draw)) = steps.next() else {
        panic!("expected a draw before readback");
    };
    let color = draw
        .iter()
        .find(|transition| transition.after == Usage::ColorAttachment)
        .unwrap();
    let Some((OffscreenStage::Readback, transfer)) = steps.next() else {
        panic!("expected readback after drawing");
    };
    assert!(transfer.contains(&Transition {
        resource: color.resource,
        before: Some(Usage::ColorAttachment),
        after: Usage::TransferSource
    }));
    assert!(
        transfer
            .iter()
            .any(|resource| resource.after == Usage::TransferDestination)
    );
    assert!(steps.next().is_none());
}

#[test]
fn visibility_stages_feed_the_draw_and_readback() {
    for textured in [false, true] {
        let mut steps = offscreen_steps(textured, true);
        let Some((OffscreenStage::Cull, cull)) = steps.next() else {
            panic!("expected cull");
        };
        let Some((OffscreenStage::Draw, draw)) = steps.next() else {
            panic!("expected draw after cull");
        };
        for after in [Usage::StorageRead, Usage::Indirect] {
            assert!(draw.iter().any(|transition| {
                transition.after == after
                    && transition.before == Some(Usage::StorageWrite)
                    && cull.iter().any(|write| {
                        write.resource == transition.resource && write.after == Usage::StorageWrite
                    })
            }));
        }
        assert!(matches!(steps.next(), Some((OffscreenStage::Readback, _))));
        assert!(steps.next().is_none());
    }
}
