use std::sync::OnceLock;

use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};
use zeph_render_graph::{
    CompiledGraph, PassId, RenderGraph, ResourceId, ResourceKind, Transition, Usage,
};

pub const SHADOW_SIZE: u32 = 1024;
pub const MAX_LIGHTING_VERTICES: usize = 8192;
pub const LIGHTING_SHADER: &str = include_str!("lighting.wgsl");
pub const TONEMAP_SHADER: &str = include_str!("tonemap.wgsl");

mod environment;
pub use environment::*;

#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
#[repr(C)]
pub struct LightingVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub albedo_metallic: [f32; 4],
    pub roughness: f32,
}

#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct LightingUniforms {
    pub camera_matrix: [[f32; 4]; 4],
    pub light_matrix: [[f32; 4]; 4],
    // The fourth eye component selects an orthographic direction over a world-space position.
    pub eye: [f32; 4],
    pub sun: [f32; 4],
    // Exposure EV, environment layer, view mode, manual sRGB encoding.
    pub settings: [f32; 4],
}

#[derive(Clone, Copy)]
pub struct LightingFrame<'a> {
    pub vertices: &'a [LightingVertex],
    pub uniforms: LightingUniforms,
}

impl LightingFrame<'_> {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.vertices.is_empty()
                && self.vertices.len() <= MAX_LIGHTING_VERTICES
                && self.vertices.len().is_multiple_of(3),
            "expected nonempty lighting triangles within the submission limit"
        );
        for vertex in self.vertices {
            let normal_squared = vertex.normal.iter().map(|value| value * value).sum::<f32>();
            ensure!(
                vertex.position.iter().all(|value| value.abs() <= 10000.0)
                    && (0.98..=1.02).contains(&normal_squared)
                    && vertex
                        .albedo_metallic
                        .iter()
                        .all(|value| (0.0..=1.0).contains(value))
                    && (0.0..=1.0).contains(&vertex.roughness),
                "invalid lighting vertex"
            );
        }
        let u = &self.uniforms;
        let [ev, environment, debug, encoding] = u.settings;
        let direction_squared = u.sun[..3].iter().map(|value| value * value).sum::<f32>();
        ensure!(
            u.camera_matrix
                .iter()
                .chain(&u.light_matrix)
                .flatten()
                .chain(&u.eye)
                .all(|value| value.is_finite())
                && matches!(u.eye[3], 0.0 | 1.0)
                && (0.98..=1.02).contains(&direction_squared)
                && (0.0..=100.0).contains(&u.sun[3])
                && (-8.0..=8.0).contains(&ev)
                && matches!(environment, 0.0 | 1.0)
                && matches!(debug, 0.0 | 1.0 | 2.0 | 3.0 | 4.0)
                && matches!(encoding, 0.0 | 1.0),
            "invalid lighting uniforms"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightingStage {
    Shadow,
    Shade,
    ToneMap,
    Present,
    Readback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightingResource {
    Shadow,
    Hdr,
    Depth,
    Environment,
    Output,
    Readback,
}

struct Plan {
    compiled: CompiledGraph,
    passes: [(PassId, LightingStage); 4],
    resources: [(ResourceId, LightingResource); 6],
}

pub fn lighting_steps(
    offscreen: bool,
) -> impl Iterator<Item = (LightingStage, &'static [Transition])> {
    let plan = plan(offscreen);
    plan.compiled.passes().iter().map(|pass| {
        let stage = plan
            .passes
            .iter()
            .find(|(id, _)| *id == pass.id())
            .unwrap()
            .1;
        (stage, pass.transitions())
    })
}

pub fn lighting_resource(offscreen: bool, id: ResourceId) -> Option<LightingResource> {
    plan(offscreen)
        .resources
        .iter()
        .find(|(resource, _)| *resource == id)
        .map(|(_, role)| *role)
}

fn plan(offscreen: bool) -> &'static Plan {
    static PLANS: [OnceLock<Plan>; 2] = [const { OnceLock::new() }; 2];
    PLANS[usize::from(offscreen)].get_or_init(|| {
        let mut graph = RenderGraph::default();
        let shadow = graph.transient_resource("sun shadow map", ResourceKind::DepthTexture);
        let hdr = graph.transient_resource("linear HDR", ResourceKind::ColorTexture);
        let depth = graph.transient_resource("camera depth", ResourceKind::DepthTexture);
        let environment = graph.import_resource(
            "environment",
            ResourceKind::ColorTexture,
            Some(Usage::Sampled),
        );
        let output = if offscreen {
            graph.transient_resource("offscreen sRGB", ResourceKind::ColorTexture)
        } else {
            graph.import_resource("surface", ResourceKind::Surface, None)
        };
        let readback = graph.transient_resource("readback", ResourceKind::Buffer);
        let shadow_pass =
            graph.add_pass("render shadows", &[], &[(shadow, Usage::DepthAttachment)]);
        let shade_pass = graph.add_pass(
            "shade in linear HDR",
            &[(shadow, Usage::Sampled), (environment, Usage::Sampled)],
            &[
                (depth, Usage::DepthAttachment),
                (hdr, Usage::ColorAttachment),
            ],
        );
        let tonemap_pass = graph.add_pass(
            "resolve exposure and tone map",
            &[(hdr, Usage::Sampled), (shadow, Usage::Sampled)],
            &[(output, Usage::ColorAttachment)],
        );
        let (last, stage, result) = if offscreen {
            let last = graph.add_pass(
                "readback",
                &[(output, Usage::TransferSource)],
                &[(readback, Usage::TransferDestination)],
            );
            (last, LightingStage::Readback, readback)
        } else {
            let last = graph.add_pass("present", &[(output, Usage::Present)], &[]);
            (last, LightingStage::Present, output)
        };
        Plan {
            compiled: graph.compile(result).expect("valid lighting pass graph"),
            passes: [
                (shadow_pass, LightingStage::Shadow),
                (shade_pass, LightingStage::Shade),
                (tonemap_pass, LightingStage::ToneMap),
                (last, stage),
            ],
            resources: [
                (shadow, LightingResource::Shadow),
                (hdr, LightingResource::Hdr),
                (depth, LightingResource::Depth),
                (environment, LightingResource::Environment),
                (output, LightingResource::Output),
                (readback, LightingResource::Readback),
            ],
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_hdr_and_output_transitions_follow_their_producers() {
        for offscreen in [true, false] {
            let steps: Vec<_> = lighting_steps(offscreen).collect();
            let (last, last_usage) = if offscreen {
                (LightingStage::Readback, Usage::TransferSource)
            } else {
                (LightingStage::Present, Usage::Present)
            };
            assert_eq!(
                steps.iter().map(|(stage, _)| *stage).collect::<Vec<_>>(),
                [
                    LightingStage::Shadow,
                    LightingStage::Shade,
                    LightingStage::ToneMap,
                    last
                ]
            );
            for (index, role, before, after) in [
                (
                    1,
                    LightingResource::Shadow,
                    Usage::DepthAttachment,
                    Usage::Sampled,
                ),
                (
                    2,
                    LightingResource::Hdr,
                    Usage::ColorAttachment,
                    Usage::Sampled,
                ),
                (
                    3,
                    LightingResource::Output,
                    Usage::ColorAttachment,
                    last_usage,
                ),
            ] {
                assert!(steps[index].1.iter().any(|change| {
                    lighting_resource(offscreen, change.resource) == Some(role)
                        && change.before == Some(before)
                        && change.after == after
                }));
            }
        }
    }
}
