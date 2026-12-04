use bytemuck::Zeroable;

use super::*;
use crate::{
    AlphaMode, Draw, DrawTexture, LightingFrame, LightingStage, LightingUniforms, Vertex,
    lighting_plan_with_visibility,
};

#[test]
fn ascii_graphs_composite_hud_at_output_resolution_before_readback() {
    let vertices = [Vertex {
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
    let frame = Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &vertices,
        material_details: &[],
        material_uvs: &[],
        draws: &draws,
        lighting: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
        visibility: None,
    };
    let mut uniforms = LightingUniforms::zeroed();
    uniforms.sun[2] = 1.0;
    let hdr = Frame {
        lighting: Some(LightingFrame {
            radiance_3d: None,
            material_decals: None,
            vertices: &[],
            uniforms,
            environment: None,
        }),
        ..frame
    };
    for source in [
        ascii::Source::Color,
        ascii::Source::Depth,
        ascii::Source::Contour,
    ] {
        let output = FrameOutput::Readback.ascii(source);
        for aa in [RasterAa::Off, RasterAa::Fxaa, RasterAa::Msaa4x] {
            let raster = raster_plan_with_visibility(frame, output, Default::default(), aa);
            assert!(raster.has_overlay());
            assert!(
                raster
                    .steps()
                    .any(|(stage, _)| matches!(stage, RasterStage::AsciiOverlay))
            );
            assert!(
                !raster
                    .steps()
                    .any(|(stage, _)| matches!(stage, RasterStage::Overlay))
            );
            let lighting = lighting_plan_with_visibility(output, hdr, None, Default::default(), aa);
            assert!(
                lighting
                    .steps()
                    .any(|(stage, _)| stage == LightingStage::AsciiOverlay)
            );
            for graph in [raster.graph(), lighting.graph()] {
                let [.., glyphs, hud, readback] = graph.passes() else {
                    panic!("expected glyph resolve, HUD and readback");
                };
                assert_eq!(glyphs.name(), "ASCII glyph resolve");
                let &[(display, Usage::ColorAttachment)] = glyphs.writes() else {
                    panic!("expected glyph output");
                };
                assert_eq!(hud.writes(), &[(display, Usage::ColorAttachment)]);
                assert!(hud.reads().iter().any(|(_, usage)| *usage == Usage::Vertex));
                assert!(hud.transitions().contains(&Transition {
                    resource: display,
                    before: Some(Usage::ColorAttachment),
                    after: Usage::ColorAttachment,
                }));
                assert_eq!(readback.reads(), &[(display, Usage::TransferSource)]);
            }
        }
    }
}
