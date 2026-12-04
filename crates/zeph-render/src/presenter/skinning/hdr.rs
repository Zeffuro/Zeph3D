use std::time::Duration;

use anyhow::{Context, Result, ensure};
use glam::{Mat3, Mat4, Vec3};
use zeph_asset::{MeshSidedness, MeshVertex, SkinAsset};
use zeph_rhi::{Extent, LightingVertex, MAX_LIGHTING_VERTICES};
use zeph_scene::Visual;

use crate::{
    AuthoredMaterial, Geometry, Project,
    materials::{IndexedSurface, View},
    scene_lighting::{LightingMesh, MaterialPrimitive, append_flat},
    skinned::SkinSample,
};

use super::{SkinnedDraw, pose_tangents};
use crate::presenter::{
    MotionHistory, MotionSource, SceneFrame, SceneRenderer, motion::HdrCorners, source_id,
};

impl SceneRenderer {
    pub(in crate::presenter) fn append_indexed_avatar(
        &mut self,
        project: &Project,
        extent: Extent,
        camera: View,
        terrain_count: usize,
        mut motion: Option<&mut MotionHistory>,
    ) -> Result<()> {
        let lighting = self
            .lighting
            .as_mut()
            .context("missing indexed HDR lighting")?;
        lighting.vertices.truncate(terrain_count);
        if let Some(history) = &mut motion {
            history.begin_hdr_view(
                extent,
                camera,
                source_id(&self.motion_source),
                source_id(&project.motion_source),
            );
            history.record_hdr_terrain(&lighting.vertices);
        }
        let runtime = self
            .runtime
            .as_ref()
            .context("missing indexed entity world")?;
        if let Some(decals) = &mut self.decals {
            decals.begin_skin_frame(runtime);
        }
        let Some(instance) = runtime.with_render_world(|world| {
            world
                .instances()
                .iter()
                .find(|instance| instance.visual == Visual::Skinned)
                .copied()
        }) else {
            return Ok(());
        };
        let avatar = self.avatar.as_ref().context("missing indexed avatar")?;
        let draw = self
            .skinning
            .as_mut()
            .context("missing indexed avatar sampler")?;
        let (sample, model) = avatar.pose(self.character.as_deref(), instance.transform);
        draw.append_hdr(
            &avatar.asset,
            sample,
            model,
            (&mut lighting.vertices, &mut lighting.material_mesh),
            motion.as_deref_mut().map(MotionHistory::hdr_corners),
        )?;
        if let Some(decals) = &mut self.decals {
            draw.record_decals(
                &avatar.asset,
                model,
                &mut decals.streamed_skins,
                &lighting.material_mesh.materials,
            );
        }
        ensure!(
            lighting.vertices.len() <= MAX_LIGHTING_VERTICES,
            "indexed avatar and terrain exceed the lighting vertex limit"
        );
        if let Some(authored) = &mut self.authored_geometry {
            authored.append_hdr(&instance, terrain_count..lighting.vertices.len(), 0..0);
        }
        if let Some(history) = motion {
            history.record_hdr(
                instance.entity,
                MotionSource::from_visual(
                    instance.visual,
                    &project.scenes[self.scene],
                    &[],
                    Some(&avatar.asset),
                ),
                (terrain_count, 0),
                (&lighting.vertices, &[]),
            );
        }
        Ok(())
    }

    pub(in crate::presenter) fn frame_skinned_hdr(
        &mut self,
        project: &Project,
        extent: Extent,
        camera: View,
        elapsed: Duration,
        mut motion: Option<&mut MotionHistory>,
    ) -> Result<SceneFrame<'_>> {
        let scene = &project.scenes[self.scene];
        let Geometry::Skinned(definition) = &scene.geometry else {
            anyhow::bail!("skinned HDR requires a skinned scene");
        };
        let asset = definition
            .loaded
            .as_deref()
            .context("missing cooked animation")?;
        let lighting = self
            .lighting
            .as_mut()
            .context("missing skinned HDR frame")?;
        let skinning = self
            .skinning
            .as_mut()
            .context("missing animation sampler")?;
        let runtime = self
            .runtime
            .as_mut()
            .context("missing skinned scene world")?;
        lighting.vertices.clear();
        lighting.material_mesh.clear();
        if let Some(history) = &mut motion {
            history.begin_hdr_view(
                extent,
                camera,
                source_id(&self.motion_source),
                source_id(&project.motion_source),
            );
        }
        let time = runtime.with_render_world(|world| -> Result<(u64, f64)> {
            for instance in world.instances() {
                if instance.visual == Visual::Skinned {
                    let start = (
                        lighting.vertices.len(),
                        lighting.material_mesh.vertices.len(),
                    );
                    skinning.append_hdr(
                        asset,
                        SkinSample::Playback(definition.playback(), world.sample_seconds()),
                        instance.transform,
                        (&mut lighting.vertices, &mut lighting.material_mesh),
                        motion.as_deref_mut().map(MotionHistory::hdr_corners),
                    )?;
                    if let Some(history) = &mut motion {
                        history.record_hdr(
                            instance.entity,
                            MotionSource::from_visual(
                                instance.visual,
                                scene,
                                &lighting.material_mesh.materials,
                                None,
                            ),
                            start,
                            (&lighting.vertices, &lighting.material_mesh.vertices),
                        );
                    }
                }
            }
            Ok((world.tick(), world.sample_seconds()))
        })?;
        lighting.prepare_mesh(camera);
        lighting.refresh_streamed_radiance(project)?;
        if let Some(particles) = &mut self.particles {
            particles.append_hdr(
                (runtime, &self.entity_skins.events),
                time,
                camera,
                &mut lighting.material_mesh,
            );
        }
        Ok(SceneFrame::from_lighting(
            scene,
            lighting,
            camera,
            elapsed,
            &mut self.draws,
        ))
    }
}

impl SkinnedDraw {
    pub(in crate::presenter) fn append_hdr(
        &mut self,
        asset: &SkinAsset,
        sample: SkinSample,
        model: Mat4,
        (flat, mesh): (&mut Vec<LightingVertex>, &mut LightingMesh),
        mut motion: Option<&mut HdrCorners>,
    ) -> Result<()> {
        let (deformed, frames) = self
            .geometry
            .sample(asset, sample, self.needs_pose_frames)?;
        let normals = Mat3::from_mat4(model).inverse().transpose();
        let transform = |vertex: MeshVertex| {
            (
                model.transform_point3(Vec3::from_array(vertex.position)),
                (normals * Vec3::from_array(vertex.normal)).normalize_or_zero(),
            )
        };
        let Some(skin) = asset.surfaces() else {
            append_flat(
                IndexedSurface {
                    vertices: deformed,
                    indices: asset.indices(),
                    material: asset.material(),
                    sidedness: MeshSidedness::Legacy,
                    pose_frames: None,
                },
                None,
                transform,
                flat,
            );
            if let Some(corners) = motion {
                corners.flat.extend(0..asset.indices().len());
            }
            return Ok(());
        };
        for (primitive, prepared) in skin.primitives.iter().zip(&self.primitives) {
            let corners = &asset.indices()[prepared.corners.clone()];
            let surface = IndexedSurface {
                vertices: deformed,
                indices: corners,
                material: primitive.material,
                sidedness: primitive.sidedness,
                pose_frames: (!frames.is_empty()).then_some(frames),
            };
            let definition = prepared
                .material
                .map(|slot| &mesh.materials[slot].definition);
            if let Some(material) = prepared.material.filter(|_| {
                primitive.sidedness != MeshSidedness::Legacy
                    || definition.is_some_and(AuthoredMaterial::uses_material_pipeline)
            }) {
                let tangents = (!prepared.tangents.is_empty()).then(|| {
                    pose_tangents(
                        &mut self.posed_tangents,
                        corners,
                        &self.rest_tangents[prepared.tangents.clone()],
                        frames,
                    );
                    self.posed_tangents.as_slice()
                });
                mesh.append(
                    MaterialPrimitive {
                        surface,
                        material,
                        first_vertex: prepared.vertex_start,
                        uv_sets: primitive.uv_sets.as_ref(),
                        tangents,
                        sort_posed_faces: true,
                        motion_corners: motion
                            .as_deref_mut()
                            .map(|corners| (&mut corners.materials, prepared.corners.start)),
                    },
                    model,
                    transform,
                );
            } else {
                append_flat(surface, definition, transform, flat);
                if let Some(corners) = &mut motion {
                    corners.flat.extend(prepared.corners.clone());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use zeph_rhi::{AlphaMode, TextureSlots};

    use crate::{HdrSettings, SceneTextureCache};

    use super::*;

    const SIZE: Extent = Extent {
        width: 960,
        height: 600,
    };

    #[test]
    fn textured_hdr_skin_updates_material_and_shadow_data_with_the_pose() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let index = project.scene_index(Some("hdr-signal-arm"))?;
        let mut renderer = SceneRenderer::authored(&project, index)?;
        let mut textures = SceneTextureCache::default();
        let mut slots = TextureSlots::default();
        renderer.prepare_textures(&project, &mut textures, |_| Ok(slots.insert(())))?;
        let mut pose = None;
        // Current-pose extraction advances the same fixed-step clock as the standard skin path.
        for tick in 0..=48 {
            let elapsed = Duration::from_secs_f64(tick as f64 / 60.0);
            let frame = renderer.frame_at_current_pose(&project, SIZE, elapsed)?;
            if tick != 0 && tick != 48 {
                continue;
            }
            frame.with_textures(&textures, None, |frame| {
                frame.validate()?;
                let lighting = frame.lighting.context("missing skinned HDR data")?;
                assert!(
                    lighting.uses_cascaded_shadows() && lighting.uses_ao() && lighting.uses_bloom()
                );
                assert_eq!(lighting.uniforms.local_light_count[0], 2);
                for mode in [AlphaMode::Opaque, AlphaMode::Mask, AlphaMode::Blend] {
                    assert!(frame.draws.iter().any(|draw| draw.alpha == mode));
                }
                assert!(
                    frame
                        .material_uvs
                        .iter()
                        .zip(frame.vertices)
                        .any(|(uv, vertex)| { uv.normal != vertex.uv })
                );
                let tangent = frame
                    .material_details
                    .iter()
                    .position(|detail| detail.tangent[3].abs() == 1.0 && detail.normal_scale > 0.0)
                    .context("missing posed normal-map tangent")?;
                let current = (
                    frame.vertices[tangent].clip_position,
                    frame.material_details[tangent].tangent,
                    lighting.uniforms.light_matrix,
                );
                if let Some((position, tangent, shadow)) = pose {
                    assert_ne!(current.0, position);
                    assert_ne!(current.1, tangent);
                    assert_ne!(current.2, shadow);
                }
                pose = Some(current);
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn older_skin_payloads_can_enable_hdr_without_texture_bindings() -> Result<()> {
        let mut project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        for id in ["signal-arm", "gltf-signal-arm"] {
            let index = project.scene_index(Some(id))?;
            project.scenes[index].hdr = Some(Box::<HdrSettings>::default());
            let mut renderer = SceneRenderer::new(&project, index)?;
            let frame = renderer.frame_at_current_pose(&project, SIZE, Duration::ZERO)?;
            frame.with_frame(None, |frame| {
                frame.validate()?;
                let lighting = frame.lighting.context("missing legacy skin HDR data")?;
                assert!(!lighting.vertices.is_empty());
                assert!(frame.vertices.is_empty() && frame.draws.is_empty());
                Ok(())
            })?;
        }
        Ok(())
    }
}
