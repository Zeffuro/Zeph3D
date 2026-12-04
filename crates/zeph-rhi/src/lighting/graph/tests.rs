use bytemuck::Zeroable;

use super::*;

#[test]
fn screen_edges_share_the_surface_pass_and_skip_diagnostics_and_temporal() {
    let mut uniforms = crate::LightingUniforms::zeroed();
    uniforms.sun[2] = 1.0;
    uniforms.view_depth[2] = -1.0;
    let mut frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(crate::LightingFrame {
            vertices: &[],
            uniforms,
            environment: None,
            radiance_3d: None,
            material_decals: None,
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let plan = |destination, temporal, aa, frame| {
        lighting_plan_with_visibility(
            destination,
            frame,
            temporal,
            IndexedFrameInputs::default(),
            aa,
        )
    };
    let surfaces = |plan: &LightingPlan| {
        plan.steps()
            .filter(|(stage, _)| *stage == LightingStage::Surface)
            .count()
    };
    let readback = FrameOutput::Readback;
    assert_eq!(surfaces(plan(readback, None, RasterAa::Off, frame)), 0);
    let lighting = frame.lighting.as_mut().unwrap();
    lighting.uniforms.screen_edges = crate::ScreenEdgeUniform {
        color_opacity: [0.04, 0.08, 0.12, 0.75],
        shape: [2.0, 0.03, 55.0, 0.0],
    };
    assert!(frame.validate().is_ok());
    for aa in [RasterAa::Off, RasterAa::Fxaa, RasterAa::Msaa4x] {
        let graph = plan(readback, None, aa, frame);
        assert!(graph.supports_screen_edges());
        assert_eq!(surfaces(graph), 1);
        assert!(graph.steps().any(|(stage, transitions)| {
            stage == LightingStage::Shade
                && transitions.iter().any(|transition| {
                    graph.resource(transition.resource) == Some(LightingResource::SurfacePosition)
                        && transition.after == Usage::Sampled
                })
        }));
    }

    let ascii = plan(FrameOutput::AsciiReadback, None, RasterAa::Off, frame);
    let temporal = plan(
        readback,
        Some(HdrTemporalInputs::Camera),
        RasterAa::Off,
        frame,
    );
    assert_eq!(surfaces(ascii), 0);
    assert_eq!(surfaces(temporal), 0);
    assert!(!ascii.supports_screen_edges() && !temporal.supports_screen_edges());

    frame.lighting.as_mut().unwrap().uniforms.ao.settings = [1.0, 1.0, 0.0, 0.0];
    assert_eq!(surfaces(plan(readback, None, RasterAa::Off, frame)), 1);
    frame.lighting.as_mut().unwrap().uniforms.ao.settings = [0.0; 4];
    frame.lighting.as_mut().unwrap().uniforms.settings[2] = 2.0;
    assert_eq!(surfaces(plan(readback, None, RasterAa::Off, frame)), 0);
}

#[test]
fn streamed_motion_plan_uses_read_only_depth_without_frame_inputs() {
    let plan = lighting_plan(
        FrameOutput::Color,
        false,
        false,
        false,
        LightingTemporal::MotionStream,
    );
    let (_, accesses) = plan
        .steps()
        .find(|(stage, _)| *stage == LightingStage::MotionReproject)
        .unwrap();
    assert!(accesses.iter().any(|access| {
        plan.resource(access.resource) == Some(LightingResource::Depth)
            && access.after == Usage::DepthTest
    }));
}

#[test]
fn hdr_input_upload_separates_flat_fetch_from_tone_map_overlay() -> anyhow::Result<()> {
    use crate::{
        AlphaMode, Draw, DrawTexture, LightingFrame, LightingUniforms, LightingVertex, Vertex,
    };

    let flat = [LightingVertex {
        normal: [0.0, 0.0, 1.0],
        ..Default::default()
    }; 3];
    let overlays = [Vertex {
        clip_position: [0.0, 0.0, 0.5, 1.0],
        color: [1.0; 4],
        ..Default::default()
    }; 3];
    let draws = [Draw {
        first_vertex: 0,
        vertex_count: 3,
        texture: Some(DrawTexture::ScreenOverlay(None)),
        alpha: AlphaMode::Opaque,
    }];
    let mut uniforms = LightingUniforms::zeroed();
    uniforms.sun[2] = 1.0;
    let mut frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &overlays,
        material_details: &[],
        material_uvs: &[],
        draws: &draws,
        lighting: Some(LightingFrame {
            radiance_3d: None,
            material_decals: None,
            vertices: &flat,
            uniforms,
            environment: None,
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    frame.validate()?;
    let graph =
        lighting_plan_for_frame(FrameOutput::Color, frame, Some(HdrTemporalInputs::Stream)).graph();
    let upload = &graph.passes()[0];
    assert_eq!(upload.name(), "upload HDR frame inputs");
    let [
        (scene, Usage::Upload),
        (flat, Usage::Upload),
        (overlay, Usage::Upload),
        (settings, Usage::Upload),
        (motion, Usage::Upload),
    ] = upload.writes()
    else {
        panic!("expected lighting, flat and overlay uploads");
    };
    for title in [
        "render shadows",
        "shade in linear HDR",
        "raster HDR motion vectors",
    ] {
        let pass = graph
            .passes()
            .iter()
            .find(|pass| pass.name() == title)
            .unwrap();
        assert!(pass.reads().contains(&(*scene, Usage::Uniform)));
        assert!(pass.reads().contains(&(*flat, Usage::Vertex)));
        assert!(!pass.reads().contains(&(*overlay, Usage::Vertex)));
        assert_eq!(
            pass.reads().contains(&(*settings, Usage::Uniform)),
            title == "raster HDR motion vectors"
        );
        assert_eq!(
            pass.reads().contains(&(*motion, Usage::Vertex)),
            title == "raster HDR motion vectors"
        );
    }
    let tone_map = graph.passes().last().unwrap();
    assert_eq!(tone_map.name(), "resolve exposure and tone map");
    assert!(tone_map.transitions().contains(&Transition {
        resource: *overlay,
        before: Some(Usage::Upload),
        after: Usage::Vertex
    }));
    assert!(!tone_map.reads().contains(&(*flat, Usage::Vertex)));

    frame.lighting.as_mut().unwrap().uniforms.settings[2] = 9.0;
    let graph = lighting_plan_for_frame(FrameOutput::Color, frame, None).graph();
    assert_eq!(graph.passes()[0].writes().len(), 2);
    Ok(())
}

#[test]
fn indexed_hdr_mixed_motion_uploads_flat_history_only_for_shading() -> anyhow::Result<()> {
    use crate::{LightingFrame, LightingUniforms, LightingVertex, VisibilityFrame, VisibilityView};

    let camera = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let flat = [LightingVertex::default(); 3];
    let frame = Frame {
        clear: [0., 0., 0., 1.],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            radiance_3d: None,
            material_decals: None,
            uniforms: LightingUniforms {
                camera_matrix: camera,
                ..LightingUniforms::zeroed()
            },
            vertices: &flat,
            environment: None,
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(VisibilityFrame::new(VisibilityView::new(camera)?, &[])),
    };
    let mut indexed = IndexedFrameInputs::default();
    indexed.shadows.reuse_local_atlas();
    let plan = |temporal| {
        lighting_plan_with_visibility(
            FrameOutput::Color,
            frame,
            Some(temporal),
            indexed,
            RasterAa::Off,
        )
    };
    for upload_history in [false, true] {
        let mixed = plan(HdrTemporalInputs::Mixed { upload_history });
        let motion = mixed
            .graph()
            .resources()
            .find(|resource| resource.name() == "HDR flat motion vertices")
            .unwrap()
            .id();
        let pass = mixed
            .graph()
            .passes()
            .iter()
            .find(|pass| pass.name() == "shade in linear HDR")
            .unwrap();
        assert!(
            mixed.graph().passes()[0]
                .writes()
                .contains(&(motion, Usage::Upload))
        );
        assert!(pass.reads().contains(&(motion, Usage::Vertex)));
        assert!(
            !mixed
                .steps()
                .any(|(stage, _)| stage == LightingStage::MotionReproject)
        );
        let indexed_only = plan(HdrTemporalInputs::Indexed { upload_history });
        assert!(
            !indexed_only
                .graph()
                .resources()
                .any(|resource| resource.name() == "HDR flat motion vertices")
        );
    }
    Ok(())
}

#[test]
fn indexed_hdr_world_layers_use_a_distinct_plan() -> anyhow::Result<()> {
    use crate::{
        AlphaMode, Draw, DrawTexture, LightingFrame, LightingUniforms, TextureSlots, Vertex,
        VisibilityFrame, VisibilityView,
    };

    let camera = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let visibility = VisibilityFrame::new(VisibilityView::new(camera)?, &[]);
    let frame = Frame {
        clear: [0., 0., 0., 1.],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            radiance_3d: None,
            material_decals: None,
            uniforms: LightingUniforms {
                camera_matrix: camera,
                ..LightingUniforms::zeroed()
            },
            vertices: &[],
            environment: None,
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(visibility),
    };
    let mut textures = TextureSlots::default();
    let draws = [Draw {
        first_vertex: 0,
        vertex_count: 3,
        texture: Some(DrawTexture::WorldCutoutSprite(textures.insert(()))),
        alpha: AlphaMode::Opaque,
    }];
    let vertices = [Vertex::default(); 3];
    let mixed = Frame {
        vertices: &vertices,
        visibility: Some(visibility.with_stream_draws(&draws)),
        ..frame
    };
    let mut indexed = IndexedFrameInputs::default();
    indexed.shadows.reuse_local_atlas();
    let plan = |frame, temporal| {
        lighting_plan_with_visibility(FrameOutput::Color, frame, temporal, indexed, RasterAa::Off)
    };
    let indexed_only = plan(frame, None);
    let with_sprite = plan(mixed, None);
    assert!(!std::ptr::eq(indexed_only, with_sprite));
    assert!(std::ptr::eq(with_sprite, plan(mixed, None)));
    assert!(std::ptr::eq(indexed_only, plan(frame, None)));
    let graph = with_sprite.graph();
    let stream = graph
        .resources()
        .find(|r| r.name() == "frame vertices")
        .unwrap()
        .id();
    let shade = graph
        .passes()
        .iter()
        .find(|pass| pass.name() == "shade in linear HDR")
        .unwrap();
    assert!(shade.reads().contains(&(stream, Usage::Vertex)));

    let temporal = plan(
        mixed,
        Some(HdrTemporalInputs::Indexed {
            upload_history: false,
        }),
    );
    let stages: Vec<_> = temporal.steps().map(|(stage, _)| stage).collect();
    assert!(stages.contains(&LightingStage::TemporalDepthCopy));
    assert!(stages.contains(&LightingStage::TemporalLayers));
    let blends = [Draw {
        texture: Some(DrawTexture::WorldSprite(textures.insert(()))),
        alpha: AlphaMode::Blend,
        ..draws[0]
    }];
    let temporal = plan(
        Frame {
            visibility: Some(visibility.with_stream_draws(&blends)),
            ..mixed
        },
        Some(HdrTemporalInputs::Indexed {
            upload_history: false,
        }),
    );
    let stages: Vec<_> = temporal.steps().map(|(stage, _)| stage).collect();
    assert!(stages.contains(&LightingStage::TemporalLayers));
    assert!(!stages.contains(&LightingStage::TemporalDepthCopy));
    Ok(())
}

#[test]
fn indexed_temporal_resolve_samples_velocity_from_hdr_shade() {
    let mode = LightingTemporal::IndexedMotion;
    let plan = plan(false, true, true, true, mode);
    let &(motion, _) = plan
        .resources
        .iter()
        .find(|(_, role)| *role == LightingResource::IndexedMotion)
        .unwrap();
    let stages: Vec<_> = lighting_steps_for_temporal_mode(false, true, true, true, mode).collect();
    let (_, shade) = stages
        .iter()
        .find(|(stage, _)| *stage == LightingStage::Shade)
        .unwrap();
    assert!(shade.contains(&Transition {
        resource: motion,
        before: None,
        after: Usage::ColorAttachment,
    }));
    let (_, resolve) = stages
        .iter()
        .find(|(stage, _)| *stage == LightingStage::TemporalResolve)
        .unwrap();
    assert!(resolve.contains(&Transition {
        resource: motion,
        before: Some(Usage::ColorAttachment),
        after: Usage::Sampled,
    }));
}

#[test]
fn temporal_history_accumulates_hdr_before_transparency_and_bloom() {
    use LightingStage::*;
    let stages: Vec<_> = lighting_steps_for_temporal(true, true, true, true, true).collect();
    assert_eq!(
        stages.iter().map(|(stage, _)| *stage).collect::<Vec<_>>(),
        [
            Shadow,
            LocalShadow,
            Surface,
            Shade,
            MotionReproject,
            TemporalResolve,
            TemporalCompose,
            Bloom,
            ToneMap,
            Readback
        ]
    );
    use LightingResource::{Depth, Hdr, TemporalColor};
    use Usage::{ColorAttachment, DepthAttachment, Sampled};
    for (stage, role, before, after) in [
        (TemporalResolve, Hdr, ColorAttachment, Sampled),
        (MotionReproject, Depth, DepthAttachment, Sampled),
        (TemporalCompose, TemporalColor, ColorAttachment, Sampled),
        (TemporalCompose, Hdr, Sampled, ColorAttachment),
        (Bloom, Hdr, ColorAttachment, Sampled),
    ] {
        let (_, transitions) = stages
            .iter()
            .find(|(candidate, _)| *candidate == stage)
            .unwrap();
        assert!(transitions.iter().any(|change| {
            lighting_resource_for_temporal(true, true, true, true, true, change.resource)
                == Some(role)
                && change.before == Some(before)
                && change.after == after
        }));
    }
}

#[test]
fn local_shadow_atlas_is_rendered_before_sampling_for_each_graph_variant() {
    for offscreen in [false, true] {
        for bloom in [false, true] {
            for ao in [false, true] {
                let stages =
                    lighting_steps_for_passes(offscreen, bloom, ao, true).collect::<Vec<_>>();
                assert_eq!(stages[0].0, LightingStage::Shadow);
                assert_eq!(stages[1].0, LightingStage::LocalShadow);
                let resource = stages[1]
                    .1
                    .iter()
                    .find(|transition| transition.after == Usage::DepthAttachment)
                    .unwrap()
                    .resource;
                assert_eq!(
                    lighting_resource_for_passes(offscreen, bloom, ao, true, resource),
                    Some(LightingResource::LocalShadow),
                );
                let (_, changes) = stages
                    .iter()
                    .find(|(stage, _)| *stage == LightingStage::Shade)
                    .unwrap();
                assert!(changes.contains(&Transition {
                    resource,
                    before: Some(Usage::DepthAttachment),
                    after: Usage::Sampled,
                }));
            }
        }
    }
}

#[test]
fn cached_local_shadow_atlas_is_imported_only_for_sampling() -> anyhow::Result<()> {
    use crate::{LightingFrame, LightingUniforms, VisibilityFrame, VisibilityView};

    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let mut uniforms = LightingUniforms::zeroed();
    uniforms.local_shadows.counts[0] = 1;
    let frame = Frame {
        clear: [0.; 4],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            radiance_3d: None,
            material_decals: None,
            uniforms,
            vertices: &[],
            environment: None,
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: Some(VisibilityFrame::new(VisibilityView::new(identity)?, &[])),
    };
    let mut indexed = IndexedFrameInputs::default();
    indexed.shadows.reuse_local_atlas();
    let plan =
        lighting_plan_with_visibility(FrameOutput::Readback, frame, None, indexed, RasterAa::Off);
    assert!(
        !plan
            .steps()
            .any(|(stage, _)| stage == LightingStage::LocalShadow)
    );
    let atlas = plan
        .graph()
        .resources()
        .find(|resource| plan.resource(resource.id()) == Some(LightingResource::LocalShadow))
        .unwrap();
    assert_eq!(atlas.initial_usage(), Some(Usage::Sampled));
    assert!(
        plan.steps()
            .flat_map(|(_, transitions)| transitions)
            .all(|transition| transition.resource != atlas.id())
    );
    Ok(())
}

fn opaque_ao_frame(vertices: &[crate::LightingVertex]) -> Frame<'_> {
    Frame {
        clear: [0., 0., 0., 1.],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(crate::LightingFrame {
            radiance_3d: None,
            material_decals: None,
            uniforms: crate::LightingUniforms {
                ao: crate::AoUniform {
                    settings: [1., 1., 0., 0.],
                },
                ..crate::LightingUniforms::zeroed()
            },
            vertices,
            environment: None,
        }),
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    }
}

#[test]
fn opaque_ao_depth_is_sampled_only_in_its_cached_shade_plan() -> anyhow::Result<()> {
    use crate::{BufferUpdate, LightingVertex, VisibilityFrame, VisibilityView};

    let flat = [LightingVertex::default(); 3];
    let streamed = opaque_ao_frame(&flat);
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let indexed_frame = Frame {
        visibility: Some(VisibilityFrame::new(VisibilityView::new(identity)?, &[])),
        ..opaque_ao_frame(&[])
    };
    let mixed_frame = Frame {
        lighting: streamed.lighting,
        ..indexed_frame
    };
    let indexed = IndexedFrameInputs {
        camera: VisibilityInputs::Direct {
            instances: BufferUpdate::Resident,
            camera: BufferUpdate::Upload,
        },
        ..Default::default()
    };
    let mut reuse_plans = Vec::new();
    for destination in [
        FrameOutput::Surface,
        FrameOutput::Color,
        FrameOutput::Readback,
    ] {
        for (frame, indexed) in [
            (streamed, IndexedFrameInputs::default()),
            (indexed_frame, indexed),
            (mixed_frame, indexed),
        ] {
            let baseline =
                lighting_plan_with_visibility(destination, frame, None, indexed, RasterAa::Off);
            let reuse = lighting_plan_with_opaque_ao_depth(destination, frame, indexed);
            assert!(!std::ptr::eq(baseline, reuse));
            assert!(std::ptr::eq(
                reuse,
                lighting_plan_with_opaque_ao_depth(destination, frame, indexed)
            ));
            assert!(reuse_plans.iter().all(|&other| !std::ptr::eq(other, reuse)));
            reuse_plans.push(reuse);

            for (plan, samples_depth) in [(baseline, false), (reuse, true)] {
                assert_eq!(plan.samples_opaque_ao_depth(), samples_depth);
                let stages: Vec<_> = plan.steps().map(|(stage, _)| stage).collect();
                let surface = stages
                    .iter()
                    .position(|&stage| stage == LightingStage::Surface)
                    .unwrap();
                let shade = stages
                    .iter()
                    .position(|&stage| stage == LightingStage::Shade)
                    .unwrap();
                let graph = plan.graph();
                let ao_depth = graph.passes()[surface]
                    .writes()
                    .iter()
                    .find_map(|&(id, usage)| {
                        (usage == Usage::DepthAttachment
                            && plan.resource(id) == Some(LightingResource::SurfaceDepth))
                        .then_some(id)
                    })
                    .unwrap();
                let shade_pass = &graph.passes()[shade];
                assert_eq!(
                    shade_pass.reads().contains(&(ao_depth, Usage::Sampled)),
                    samples_depth
                );
                assert_eq!(
                    shade_pass.transitions().contains(&Transition {
                        resource: ao_depth,
                        before: Some(Usage::DepthAttachment),
                        after: Usage::Sampled,
                    }),
                    samples_depth
                );
                assert!(shade_pass.writes().iter().any(|&(id, usage)| {
                    id != ao_depth
                        && usage == Usage::DepthAttachment
                        && plan.resource(id) == Some(LightingResource::Depth)
                }));
                let lifetime = graph
                    .transient_lifetimes()
                    .iter()
                    .find(|life| life.resource == ao_depth)
                    .unwrap();
                assert_eq!(lifetime.first_pass_index, surface);
                assert_eq!(
                    lifetime.last_pass_index,
                    if samples_depth { shade } else { surface }
                );
            }
        }
    }
    Ok(())
}

#[test]
fn opaque_ao_depth_request_preserves_ineligible_plans() -> anyhow::Result<()> {
    use crate::{VisibilityFrame, VisibilityView};

    let frame = opaque_ao_frame(&[]);
    let mut no_ao = frame;
    no_ao.lighting.as_mut().unwrap().uniforms.ao.settings[1] = 0.;
    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let mut ray_frame = Frame {
        visibility: Some(VisibilityFrame::new(VisibilityView::new(identity)?, &[])),
        ..frame
    };
    ray_frame
        .lighting
        .as_mut()
        .unwrap()
        .uniforms
        .local_shadows
        .counts[0] = 1;
    for (destination, frame, indexed) in [
        (FrameOutput::Color, no_ao, IndexedFrameInputs::default()),
        (
            FrameOutput::AsciiSurface,
            frame,
            IndexedFrameInputs::default(),
        ),
        (
            FrameOutput::AsciiDepthReadback,
            frame,
            IndexedFrameInputs::default(),
        ),
        (
            FrameOutput::Color,
            frame,
            IndexedFrameInputs {
                weighted: true,
                ..Default::default()
            },
        ),
        (
            FrameOutput::Color,
            ray_frame,
            IndexedFrameInputs {
                ray_shadows: true,
                ..Default::default()
            },
        ),
    ] {
        let baseline =
            lighting_plan_with_visibility(destination, frame, None, indexed, RasterAa::Off);
        let requested = lighting_plan_with_opaque_ao_depth(destination, frame, indexed);
        assert!(std::ptr::eq(baseline, requested));
        assert!(!requested.samples_opaque_ao_depth());
    }
    Ok(())
}
