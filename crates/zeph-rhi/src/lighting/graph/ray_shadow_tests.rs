use bytemuck::Zeroable;

use super::*;

#[test]
fn indexed_ray_shadow_mask_uses_surface_depth_before_lighting() {
    use crate::{BufferUpdate, LightingFrame, LightingUniforms, VisibilityFrame, VisibilityView};
    use LightingStage::*;

    let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    let frame = Frame {
        clear: [0.; 4],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            uniforms: LightingUniforms::zeroed(),
            vertices: &[],
            environment: None,
        }),
        visibility: Some(VisibilityFrame::new(
            VisibilityView::new(identity).unwrap(),
            &[],
        )),
    };
    let make_plan = |mode, layers, weighted, ray_shadows| {
        cached_plan(
            FrameOutput::Readback,
            LightingEffects {
                bloom: false,
                ao: true,
                local_shadows: true,
                opaque_ao_depth: false,
            },
            mode,
            LightingInputs::for_frame(frame, None),
            IndexedFrameInputs {
                camera: VisibilityInputs::Direct {
                    instances: BufferUpdate::Resident,
                    camera: BufferUpdate::Upload,
                },
                weighted,
                ray_shadows,
                ..Default::default()
            },
            RasterAa::Off,
            layers,
        )
    };
    for (mode, layers, weighted, consumer) in [
        (
            LightingTemporal::Off,
            Layers::None,
            true,
            WeightedAccumulation,
        ),
        (
            LightingTemporal::IndexedMotion,
            Layers::ReadOnly,
            false,
            TemporalLayers,
        ),
    ] {
        let baseline = make_plan(mode, layers, weighted, false);
        assert!(!baseline.steps().any(|(stage, _)| stage == RayShadowMask));
        let plan = make_plan(mode, layers, weighted, true);
        assert!(std::ptr::eq(plan, make_plan(mode, layers, weighted, true)));
        let stages: Vec<_> = plan.steps().map(|(stage, _)| stage).collect();
        let index = stages
            .iter()
            .position(|stage| *stage == RayShadowMask)
            .unwrap();
        assert_eq!(
            stages[index - 1..=index + 1],
            [Surface, RayShadowMask, Shade]
        );
        let passes = plan.graph().passes();
        let [(depth, Usage::Sampled)] = passes[index].reads() else {
            panic!("expected ray tracing to read the visible surface depth");
        };
        let [(mask, Usage::StorageWrite)] = passes[index].writes() else {
            panic!("expected ray tracing to write the local shadow mask");
        };
        assert_eq!(plan.resource(*depth), Some(LightingResource::SurfaceDepth));
        assert_eq!(plan.resource(*mask), Some(LightingResource::RayShadowMask));
        assert!(
            passes[index - 1]
                .writes()
                .contains(&(*depth, Usage::DepthAttachment))
        );
        assert!(passes[index + 1].reads().contains(&(*mask, Usage::Sampled)));
        let consumer = stages.iter().position(|stage| *stage == consumer).unwrap();
        assert!(passes[consumer].reads().contains(&(*mask, Usage::Sampled)));
    }
}
