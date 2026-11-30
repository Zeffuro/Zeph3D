use std::time::Duration;

use anyhow::{Context, Result};
use glam::{Mat4, Quat, Vec3, Vec4};
use zeph_rhi::{Extent, Vertex};
use zeph_scene::Visual;

use crate::{
    Project,
    hybrid::{self, Hybrid, PickTarget},
    materials::View,
    scene_lighting::PreparedLighting,
};

use super::{HybridPickFrame, MotionHistory, MotionSource, SceneFrame, SceneRenderer, source_id};

impl SceneRenderer {
    pub(super) fn frame_hybrid_hdr(
        &mut self,
        project: &Project,
        hybrid: &Hybrid,
        extent: Extent,
        (camera, rotation): (View, Quat),
        elapsed: Duration,
        mut motion: Option<&mut MotionHistory>,
    ) -> Result<SceneFrame<'_>> {
        let meshes = self
            .hdr_meshes
            .as_mut()
            .context("missing HDR mesh staging")?;
        let lighting = self.lighting.as_mut().context("missing hybrid HDR frame")?;
        let runtime = self.runtime.as_mut().context("missing hybrid world")?;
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
        runtime.with_render_world(|world| -> Result<()> {
            for instance in world.instances() {
                if matches!(instance.visual, Visual::Mesh(_)) {
                    let rendered = super::mesh_lod::select(
                        project,
                        *instance,
                        camera.clip,
                        extent,
                        &mut self.mesh_lod_samples,
                    );
                    let start = (
                        lighting.vertices.len(),
                        lighting.material_mesh.vertices.len(),
                    );
                    meshes.append(
                        project,
                        &self.surfaces,
                        &rendered,
                        &mut lighting.vertices,
                        &mut lighting.material_mesh,
                        motion.as_deref_mut().map(MotionHistory::hdr_corners),
                    )?;
                    if let Some(history) = &mut motion {
                        history.record_hdr(
                            instance.entity,
                            Some(MotionSource::Visual(rendered.visual)),
                            start,
                            (&lighting.vertices, &lighting.material_mesh.vertices),
                        );
                    }
                }
            }
            if self.selected == Some(PickTarget::Mesh) {
                for vertex in &mut lighting.vertices {
                    hybrid::highlight_mesh(&mut vertex.albedo_metallic);
                }
                for vertex in &mut lighting.material_mesh.vertices {
                    hybrid::highlight_mesh(&mut vertex.color);
                }
            }
            lighting.prepare_mesh(camera);
            lighting.refresh_streamed_radiance(project)?;
            let mesh = &mut lighting.material_mesh;
            let mesh_vertices = lighting.vertices.len() + mesh.vertices.len();
            hybrid::append_sprites(
                hybrid,
                world.instances(),
                camera,
                rotation,
                self.selected,
                &mut mesh.vertices,
                |range, position| {
                    if let Some(position) = position {
                        let depth = camera.view_depth.dot(position.extend(1.0));
                        mesh.blend_order.push((mesh.ranges.len(), depth));
                    }
                    mesh.ranges.push(range);
                },
            );
            mesh.sort_transparency();
            self.pick_geometry = Some(HybridPickFrame {
                extent,
                mesh_vertices,
                blended: hybrid.blended_sprites(),
                hdr_clip: Some(camera.clip),
            });
            Ok(())
        })?;
        Ok(SceneFrame::from_lighting(
            &project.scenes[self.scene],
            lighting,
            camera,
            elapsed,
            &mut self.draws,
        ))
    }
}

pub(super) fn project_pick_vertices(
    lighting: &PreparedLighting,
    clip: Mat4,
    out: &mut Vec<Vertex>,
) {
    let mesh = &lighting.material_mesh;
    let (mesh, sprites) = mesh.vertices.split_at(mesh.details.len());
    out.clear();
    out.extend(
        lighting
            .vertices
            .iter()
            .map(|vertex| Vec3::from_array(vertex.position).extend(1.0))
            .chain(
                mesh.iter()
                    .map(|vertex| Vec4::from_array(vertex.clip_position)),
            )
            .map(|world| Vertex {
                clip_position: (clip * world).to_array(),
                ..Vertex::default()
            }),
    );
    out.extend_from_slice(sprites);
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn hdr_hybrid_pairs_spinning_mesh_corners_and_reseeds_on_projection_change() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let id = project.scene_index(Some("hdr-world-sprites"))?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let mut renderer = SceneRenderer::new(&project, id)?;
        let mut history = MotionHistory::default();
        let (_, first) =
            renderer.frame_with_motion(&project, extent, Duration::ZERO, &mut history)?;
        let first = first.context("missing first mesh motion frame")?;
        assert!(!first.continuous);
        assert!(first.hdr.unwrap().flat.iter().all(|v| v.history_valid == 0));
        history.commit();

        let elapsed = Duration::from_millis(100);
        let (scene, second) =
            renderer.frame_with_motion(&project, extent, elapsed, &mut history)?;
        let second = second.context("missing second mesh motion frame")?;
        assert!(second.continuous);
        let motion = second.hdr.unwrap();
        assert_eq!(
            motion.flat.len() + motion.materials.len() + 18,
            scene.vertex_count()
        );
        assert!(motion.flat.iter().all(|v| v.history_valid == 1));
        assert!(
            motion
                .flat
                .iter()
                .any(|v| v.current_clip != v.previous_clip)
        );
        history.commit();

        renderer.toggle_projection();
        let (_, change) = renderer.frame_with_motion(&project, extent, elapsed, &mut history)?;
        let change = change.context("missing motion frame after projection change")?;
        assert!(!change.continuous);
        assert!(
            change
                .hdr
                .unwrap()
                .flat
                .iter()
                .all(|v| v.history_valid == 0)
        );
        Ok(())
    }

    #[test]
    fn hdr_hybrid_preserves_depth_and_alpha_picking() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let ldr_id = project.scene_index(Some("world-sprite-blend"))?;
        let hdr_id = project.scene_index(Some("hdr-world-sprites"))?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        let mut ldr = SceneRenderer::new(&project, ldr_id)?;
        let mut hdr = SceneRenderer::new(&project, hdr_id)?;
        ldr.frame(&project, extent, Duration::ZERO)?;
        hdr.frame(&project, extent, Duration::ZERO)?;
        let mut mesh = false;
        let mut sprite = false;
        let mut miss = false;
        for y in (90..520).step_by(23) {
            for x in (245..760).step_by(19) {
                let cursor = [f64::from(x), f64::from(y)];
                let hit = hdr.pick(extent, cursor);
                assert_eq!(hit, ldr.pick(extent, cursor), "pick at {cursor:?}");
                match hit {
                    Some(PickTarget::Mesh) => mesh = true,
                    Some(PickTarget::Sprite(_)) => sprite = true,
                    None => miss = true,
                }
            }
        }
        assert!(mesh && sprite && miss);
        Ok(())
    }
}
