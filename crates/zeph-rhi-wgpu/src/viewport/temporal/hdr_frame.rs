use std::sync::{Arc, Weak};

use anyhow::Result;
use glam::Mat4;
use zeph_rhi::{
    AlphaMode, Draw, Extent, Frame, HdrMotion, HdrTemporalInputs, LightingStage,
    MaterialDecalFrame, MaterialDecalUniform, ResidentVisibilityInstances, TextureHandle, Vertex,
    radiance_3d::Plan,
};

use crate::{
    lighting::HdrTemporalPass,
    render::{FrameTarget, RenderDevice},
    visibility::IndexedShadeSubmission,
};

use super::{
    HdrInput, HdrReprojection, Settings, Temporal,
    hdr::{HdrResolve, Inputs as HdrInputs},
    history::{Geometry, IndexedPose, Sample},
    next_phase, next_samples, offset_ndc,
};

impl Temporal {
    pub(in crate::viewport) fn prepare_hdr(
        &mut self,
        render: &mut RenderDevice,
        frame: Frame<'_>,
        visualize_motion: bool,
    ) -> Result<zeph_rhi::IndexedTransparency> {
        let mut prepared = frame;
        if !visualize_motion && let Some(mut batch) = frame.visibility {
            batch.view = crate::visibility::temporal_cull_view(batch.view, self.extent)?;
            prepared.visibility = Some(batch);
        }
        let transparency =
            render.prepare_temporal_lighting(self.extent, prepared, visualize_motion)?;
        if self.hdr.is_none() {
            self.hdr = Some(Box::new(HdrResolve::new(&render.device)?));
        }
        let material_decals = !visualize_motion
            && frame
                .lighting
                .and_then(|lighting| lighting.material_decals)
                .is_some_and(|decals| decals.projectors.count_and_grid[0] != 0);
        #[cfg(windows)]
        let decal_response = material_decals
            && render.supports_decal_response()
            && frame.lighting.is_some_and(|lighting| {
                crate::dlss::Camera::supports(
                    Mat4::from_cols_array_2d(&lighting.uniforms.camera_matrix),
                    lighting.uniforms.eye,
                )
            });
        self.hdr.as_mut().unwrap().prepare(
            &render.device,
            &self.resolve,
            HdrInputs {
                source: render.temporal_hdr_color(),
                motion: &self.motion,
                depth: self.history.each_ref().map(|slot| &slot.depth),
                color: self.history.each_ref().map(|slot| &slot.color),
                settings: &self.settings,
                material_decals,
                #[cfg(windows)]
                decal_response,
            },
        )?;
        Ok(transparency)
    }

    pub(in crate::viewport) fn prepare_hdr_motion(
        &mut self,
        render: &mut RenderDevice,
        frame: Frame<'_>,
        motion: HdrMotion<'_>,
    ) -> Result<()> {
        render.prepare_hdr_velocity(
            frame,
            motion,
            &self.settings,
            self.history.each_ref().map(|slot| &slot.depth),
        )
    }

    pub(in crate::viewport) fn prepare_indexed_hdr_motion(
        &mut self,
        render: &mut RenderDevice,
        frame: Frame<'_>,
        explicit_flat: bool,
        visualize_motion: bool,
        prior_bases: usize,
    ) -> Result<()> {
        render.prepare_temporal_indexed_hdr_motion(
            frame,
            &self.settings,
            self.history.each_ref().map(|slot| &slot.depth),
            explicit_flat,
            visualize_motion,
            prior_bases,
        )
    }

    pub(in crate::viewport) fn encode_hdr(
        &mut self,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        input: HdrInput<'_>,
        shade_submission: Option<&mut Option<IndexedShadeSubmission>>,
    ) -> Result<super::EncodedTemporal> {
        let HdrInput {
            mut frame,
            motion,
            clip,
            continuous,
            reprojection,
            visualize_motion,
        } = input;
        let explicit_flat = reprojection == HdrReprojection::Mixed;
        self.pending = None;
        let prior = self
            .committed
            .as_ref()
            .filter(|sample| sample.visualize_motion == visualize_motion)
            .and_then(|sample| match &sample.geometry {
                Geometry::Hdr {
                    pose,
                    reprojection: old,
                } if *old == reprojection
                    || matches!(
                        (*old, reprojection),
                        (HdrReprojection::Camera, HdrReprojection::Indexed)
                            | (HdrReprojection::Indexed, HdrReprojection::Camera)
                    ) =>
                {
                    Some((sample, pose.as_ref()))
                }
                _ => None,
            });
        let pose = HdrPose::new(frame, clip, prior.map(|(_, pose)| pose));
        let terrain = self.terrain_appearance(frame);
        let previous = prior.filter(|(sample, old)| {
            continuous
                && sample.terrain == terrain
                && pose.environment == old.environment
                && pose.same_material_decals(old)
                && (visualize_motion || pose.same_radiance(old))
                && match reprojection {
                    HdrReprojection::Camera => {
                        pose.same_geometry(old)
                            && pose.lod_view() == old.lod_view()
                            && pose.indexed().is_none_or(|current| {
                                !current.has_camera_distances()
                                    || old.indexed().is_some_and(|old| current.eye == old.eye)
                            })
                    }
                    HdrReprojection::Stream => true,
                    HdrReprojection::Indexed | HdrReprojection::Mixed => {
                        pose.indexed_slots_from(old, explicit_flat).is_some()
                    }
                }
        });
        let old_sample = previous.map(|(sample, _)| sample);
        let phase = if visualize_motion {
            0
        } else {
            next_phase(old_sample)
        };
        let jitter = super::JITTER[phase];
        #[cfg(windows)]
        let native_upscale = !visualize_motion
            && render.upscale_input().is_some()
            && crate::dlss::Camera::supports(clip, pose.eye);
        #[cfg(windows)]
        let (phase, jitter) = if native_upscale {
            render
                .native
                .dx12_upscaler
                .borrow()
                .as_ref()
                .and_then(|upscaler| {
                    upscaler.jitter(old_sample.map_or(0, |sample| sample.phase + 1))
                })
                .unwrap_or((phase, jitter))
        } else {
            (phase, jitter)
        };
        let current = pose.jittered_clip(jitter, self.extent);
        let stationary = !visualize_motion
            && previous.is_some_and(|(_, old)| pose.same_camera(old) && pose.same_geometry(old));
        let decal_history = previous
            .filter(|_| !stationary && !visualize_motion)
            .and_then(|(_, old)| {
                let decals = frame.lighting.unwrap().material_decals?;
                (decals.projectors.count_and_grid[0] != 0).then_some((
                    [pose.clip, old.clip],
                    decals,
                    pose.clip == old.clip && decals.grid_extent == self.extent,
                ))
            });
        #[cfg(windows)]
        let decal_history =
            decal_history.filter(|_| !native_upscale || render.supports_decal_response());
        #[cfg(windows)]
        let zero_response = native_upscale && render.decal_response_uses_zero();
        #[cfg(not(windows))]
        let zero_response = false;
        let settings = Settings::new(self.extent, jitter, old_sample, stationary);
        let hdr = self.hdr.as_ref().expect("prepared HDR temporal resolve");
        let temporal_inputs;
        let transform = match reprojection {
            HdrReprojection::Camera => {
                temporal_inputs = HdrTemporalInputs::Camera;
                previous.map_or(Mat4::IDENTITY, |(sample, old)| {
                    old.jittered_clip(sample.jitter, self.extent) * current.inverse()
                })
            }
            HdrReprojection::Indexed | HdrReprojection::Mixed => {
                self.prior_instance_poses.clear();
                let clip = previous.map_or(Mat4::IDENTITY, |(sample, old)| {
                    let poses = pose
                        .indexed_slots_from(old, explicit_flat)
                        .expect("matching indexed slots");
                    render.pack_previous_indexed_poses(
                        frame,
                        poses,
                        &old.indexed().expect("matching indexed slots").eye,
                        old.lod_view(),
                        visualize_motion,
                        &mut self.prior_instance_poses,
                    );
                    old.jittered_clip(sample.jitter, self.extent)
                });
                let upload_history = !self.prior_instance_poses.is_empty()
                    || !explicit_flat && previous.is_some() && pose.indexed_flat.is_some();
                temporal_inputs = if explicit_flat {
                    HdrTemporalInputs::Mixed { upload_history }
                } else {
                    HdrTemporalInputs::Indexed { upload_history }
                };
                clip
            }
            HdrReprojection::Stream => {
                temporal_inputs = HdrTemporalInputs::Stream;
                Mat4::IDENTITY
            }
        };
        let upload = || {
            render
                .queue
                .write_buffer(&self.settings, 0, bytemuck::bytes_of(&settings));
            if let Some((cameras, decals, use_tiles)) = decal_history {
                hdr.write_decal_history(&render.queue, cameras, decals, use_tiles, zero_response);
            }
            match temporal_inputs {
                HdrTemporalInputs::Camera => hdr.write(&render.queue, transform.to_cols_array_2d()),
                HdrTemporalInputs::Stream => {
                    render.write_hdr_velocity(motion.expect("prepared HDR motion"))
                }
                HdrTemporalInputs::Indexed {
                    upload_history: true,
                } => {
                    render.write_temporal_indexed_hdr_motion(transform, &self.prior_instance_poses);
                }
                HdrTemporalInputs::Indexed {
                    upload_history: false,
                } => {}
                HdrTemporalInputs::Mixed { upload_history } => {
                    render.write_temporal_mixed_hdr_motion(
                        motion.expect("prepared flat HDR motion").flat,
                    );
                    if upload_history {
                        render.write_temporal_indexed_hdr_motion(
                            transform,
                            &self.prior_instance_poses,
                        );
                    }
                }
            }
        };
        frame.lighting.as_mut().unwrap().uniforms.camera_matrix = current.to_cols_array_2d();
        let frame = jitter_world_layers(frame, jitter, self.extent, &mut self.world_layers);
        let current_depth = &self.history[self.write].depth;
        #[cfg(windows)]
        let upscale_camera = native_upscale.then(|| {
            crate::dlss::Camera::from_clip(
                clip,
                previous.map(|(_, pose)| pose.clip),
                pose.eye,
                jitter,
            )
        });
        let debug = visualize_motion.then(|| {
            self.motion_display
                .as_ref()
                .expect("prepared motion visualization")
        });
        let encode_velocity = |encoder: &mut wgpu::CommandEncoder| {
            render.encode_hdr_velocity(encoder, frame, current_depth, &self.motion, self.write ^ 1);
        };
        let pass =
            |encoder: &mut wgpu::CommandEncoder, stage, target: &wgpu::TextureView| match stage {
                LightingStage::TemporalResolve => {
                    #[cfg(windows)]
                    if upscale_camera.is_some() {
                        return;
                    }
                    hdr.resolve(encoder, &self.resolve, self.write, decal_history.is_some());
                }
                LightingStage::TemporalCompose => {
                    #[cfg(windows)]
                    if upscale_camera.is_some() {
                        let source = render.temporal_hdr_color();
                        if source != target {
                            hdr.present_input(&render.device, encoder, source, target);
                        }
                        return;
                    }
                    hdr.present(encoder, target, self.write);
                }
                LightingStage::MotionReproject => match reprojection {
                    HdrReprojection::Camera => hdr.reproject_depth(encoder, self.write),
                    HdrReprojection::Stream => encode_velocity(encoder),
                    HdrReprojection::Indexed | HdrReprojection::Mixed => {
                        unreachable!("indexed HDR shade writes motion")
                    }
                },
                LightingStage::MotionDisplay => debug
                    .expect("prepared motion visualization")
                    .present(encoder, target, self.write),
                _ => unreachable!("expected an HDR temporal stage"),
            };
        #[cfg(windows)]
        let upscale = |encoder: &mut wgpu::CommandEncoder, source: &wgpu::TextureView| {
            let decal_response = decal_history
                .is_some()
                .then(|| hdr.decal_response(encoder, self.write))
                .flatten();
            render.upscale_hdr(
                encoder,
                crate::dlss::Inputs {
                    color: source.texture(),
                    depth: current_depth,
                    motion: &self.motion,
                    decal_response,
                    camera: upscale_camera.as_ref().expect("active upscaler camera"),
                    exposure_ev: frame.lighting.unwrap().uniforms.settings[0],
                },
            )
        };
        let pass = HdrTemporalPass {
            encode: &pass,
            #[cfg(windows)]
            upscale: upscale_camera.as_ref().map(|_| &upscale as &_),
            inputs: temporal_inputs,
            upload: &upload,
            velocity: reprojection == HdrReprojection::Stream,
            indexed_motion: reprojection
                .writes_shade_motion()
                .then_some((&self.motion, self.write ^ 1)),
            visualize_motion,
        };
        let graph = render.encode_lighting(
            encoder,
            FrameTarget::new(output, current_depth, zeph_rhi::FrameOutput::Color),
            frame,
            Some(&pass),
            shade_submission,
        )?;
        let samples = next_samples(old_sample);
        self.pending = Some(Sample {
            phase,
            jitter,
            samples,
            visualize_motion,
            terrain,
            sprites: None,
            geometry: Geometry::Hdr {
                pose: Box::new(pose),
                reprojection,
            },
        });
        Ok(super::EncodedTemporal { samples, graph })
    }
}

pub(super) struct HdrPose {
    geometry: HdrGeometry,
    indexed_flat: Option<Arc<[u8]>>,
    clip: Mat4,
    eye: [f32; 4],
    environment: Option<(TextureHandle, bool)>,
    material_decals: Option<Arc<DecalAppearance>>,
    radiance: Option<Weak<Plan>>,
}

enum HdrGeometry {
    Indexed(IndexedPose),
    Stream(Arc<StreamGeometry>),
}

struct StreamGeometry {
    draws: Box<[Draw]>,
    bytes: Box<[u8]>,
}

struct DecalAppearance {
    atlases: [TextureHandle; 2],
    projectors: MaterialDecalUniform,
}

impl DecalAppearance {
    fn matches(&self, frame: MaterialDecalFrame<'_>, count: usize) -> bool {
        self.atlases == [frame.color_atlas, frame.data_atlas]
            && self.projectors.count_and_grid[0] as usize == count
            && bytemuck::cast_slice::<_, u8>(&self.projectors.projectors[..count])
                == bytemuck::cast_slice::<_, u8>(&frame.projectors.projectors[..count])
            && self.projectors.rects == frame.projectors.rects
    }

    fn capture(frame: MaterialDecalFrame<'_>, previous: Option<&Arc<Self>>) -> Option<Arc<Self>> {
        let count = frame.projectors.count_and_grid[0] as usize;
        if count == 0 {
            return None;
        }
        Some(
            previous
                .filter(|previous| previous.matches(frame, count))
                .map_or_else(
                    || {
                        Arc::new(Self {
                            atlases: [frame.color_atlas, frame.data_atlas],
                            projectors: *frame.projectors,
                        })
                    },
                    Arc::clone,
                ),
        )
    }
}

impl HdrPose {
    pub(super) fn new(frame: Frame<'_>, clip: Mat4, previous: Option<&Self>) -> Self {
        let lighting = frame.lighting.unwrap();
        let indexed_flat =
            (frame.visibility.is_some() && !lighting.vertices.is_empty()).then(|| {
                let bytes = bytemuck::cast_slice(lighting.vertices);
                previous
                    .and_then(|pose| pose.indexed_flat.as_ref())
                    .filter(|old| old.as_ref() == bytes)
                    .map_or_else(|| Arc::from(bytes), Arc::clone)
            });
        let geometry = if let Some(batch) = frame.visibility {
            let previous = previous.and_then(|pose| match &pose.geometry {
                HdrGeometry::Indexed(indexed) => Some(indexed),
                HdrGeometry::Stream(_) => None,
            });
            HdrGeometry::Indexed(IndexedPose::new(batch, frame.draws, previous))
        } else {
            let draws = solid_draws(frame);
            let cached = previous.and_then(|pose| match &pose.geometry {
                HdrGeometry::Stream(old)
                    if draws.iter().eq(old.draws.iter()) && old.matches(frame, draws) =>
                {
                    Some(old.clone())
                }
                _ => None,
            });
            HdrGeometry::Stream(
                cached.unwrap_or_else(|| Arc::new(StreamGeometry::capture(frame, draws))),
            )
        };
        Self {
            geometry,
            indexed_flat,
            clip,
            eye: lighting.uniforms.eye,
            environment: lighting
                .environment
                .map(|handle| (handle, lighting.shows_sky())),
            material_decals: lighting.material_decals.and_then(|frame| {
                DecalAppearance::capture(
                    frame,
                    previous.and_then(|pose| pose.material_decals.as_ref()),
                )
            }),
            radiance: lighting
                .radiance_3d
                .filter(|_| frame.uses_3d_radiance())
                .map(Arc::downgrade),
        }
    }

    pub(super) fn same_geometry(&self, other: &Self) -> bool {
        if !self.same_indexed_flat(other) {
            return false;
        }
        match (&self.geometry, &other.geometry) {
            (HdrGeometry::Indexed(a), HdrGeometry::Indexed(b)) => a.same_geometry(b),
            (HdrGeometry::Stream(a), HdrGeometry::Stream(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn same_radiance(&self, previous: &Self) -> bool {
        match (&self.radiance, &previous.radiance) {
            (Some(current), Some(old)) => Weak::ptr_eq(current, old),
            (None, None) => true,
            _ => false,
        }
    }

    fn same_material_decals(&self, previous: &Self) -> bool {
        match (&self.material_decals, &previous.material_decals) {
            (Some(current), Some(old)) => Arc::ptr_eq(current, old),
            (None, None) => true,
            _ => false,
        }
    }

    fn indexed_slots_from<'a>(
        &self,
        previous: &'a Self,
        explicit_flat: bool,
    ) -> Option<&'a ResidentVisibilityInstances> {
        if !explicit_flat && !self.same_indexed_flat(previous) {
            return None;
        }
        match (&self.geometry, &previous.geometry) {
            (HdrGeometry::Indexed(current), HdrGeometry::Indexed(old)) => {
                current.slots_from(old, explicit_flat)
            }
            _ => None,
        }
    }

    fn same_indexed_flat(&self, previous: &Self) -> bool {
        match (&self.indexed_flat, &previous.indexed_flat) {
            (Some(current), Some(old)) => Arc::ptr_eq(current, old),
            (None, None) => true,
            _ => false,
        }
    }

    fn lod_view(&self) -> Option<zeph_rhi::VisibilityLodView> {
        self.indexed().and_then(IndexedPose::lod_view)
    }

    pub(super) fn indexed(&self) -> Option<&IndexedPose> {
        match &self.geometry {
            HdrGeometry::Indexed(indexed) => Some(indexed),
            HdrGeometry::Stream(_) => None,
        }
    }

    pub(super) fn same_camera(&self, other: &Self) -> bool {
        self.clip == other.clip && self.eye == other.eye
    }

    fn jittered_clip(&self, jitter: [f32; 2], extent: Extent) -> Mat4 {
        let [x, y] = offset_ndc(jitter, extent);
        let mut clip = self.clip.to_cols_array_2d();
        for column in &mut clip {
            column[0] += x * column[3];
            column[1] += y * column[3];
        }
        Mat4::from_cols_array_2d(&clip)
    }
}

impl StreamGeometry {
    fn capture(frame: Frame<'_>, draws: &[Draw]) -> Self {
        let mut bytes = Vec::with_capacity(solid_bytes(frame, draws).map(<[u8]>::len).sum());
        for slice in solid_bytes(frame, draws) {
            bytes.extend_from_slice(slice);
        }
        Self {
            draws: Box::from(draws),
            bytes: bytes.into_boxed_slice(),
        }
    }

    fn matches(&self, frame: Frame<'_>, draws: &[Draw]) -> bool {
        let mut expected = self.bytes.as_ref();
        for bytes in solid_bytes(frame, draws) {
            let Some((head, tail)) = expected.split_at_checked(bytes.len()) else {
                return false;
            };
            if head != bytes {
                return false;
            }
            expected = tail;
        }
        expected.is_empty()
    }
}

fn solid_draws(frame: Frame<'_>) -> &[Draw] {
    let len = frame
        .draws
        .iter()
        .take_while(|draw| {
            draw.alpha != AlphaMode::Blend && draw.lighting_material_bindings().is_some()
        })
        .count();
    &frame.draws[..len]
}

fn solid_bytes<'a>(frame: Frame<'a>, draws: &'a [Draw]) -> impl Iterator<Item = &'a [u8]> {
    std::iter::once(bytemuck::cast_slice(frame.lighting.unwrap().vertices)).chain(
        draws.iter().flat_map(move |draw| {
            let start = draw.first_vertex as usize;
            let end = start + draw.vertex_count as usize;
            [
                bytemuck::cast_slice(&frame.vertices[start..end]),
                bytemuck::cast_slice(&frame.material_details[start..end]),
                bytemuck::cast_slice(&frame.material_uvs[start..end]),
            ]
        }),
    )
}

pub(super) fn jitter_world_layers<'a>(
    frame: Frame<'a>,
    jitter: [f32; 2],
    extent: Extent,
    scratch: &'a mut Vec<Vertex>,
) -> Frame<'a> {
    let mut draws = frame
        .hdr_composition_draws()
        .iter()
        .filter(|draw| {
            draw.is_hdr_world_guide() || draw.is_particle() || draw.hdr_world_sprite().is_some()
        })
        .peekable();
    if jitter == [0.0, 0.0] || draws.peek().is_none() {
        return frame;
    }
    let [x, y] = offset_ndc(jitter, extent);
    scratch.clear();
    scratch.extend_from_slice(frame.vertices);
    for draw in draws {
        let start = draw.first_vertex as usize;
        let end = start + draw.vertex_count as usize;
        for vertex in &mut scratch[start..end] {
            let clip = &mut vertex.clip_position;
            clip[0] += x * clip[3];
            clip[1] += y * clip[3];
        }
    }
    Frame {
        vertices: scratch,
        ..frame
    }
}
