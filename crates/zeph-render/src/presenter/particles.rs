use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use glam::{Vec2, Vec3, Vec4};
use zeph_rhi::Vertex;
use zeph_scene::{EntityId, Runtime};

use crate::{
    EntityScene, ParticleEmitterSettings,
    geometry::QUAD_VERTICES,
    materials::View,
    particles::{BurstTrack, Particle},
    scene_lighting::LightingMesh,
    skinned::SkinnedScene,
};

use super::{
    SceneRenderer,
    skinning::EntityEventTracks,
    submit::{SurfaceKind, SurfaceRange},
};

pub(super) struct ParticleScene {
    emitters: Vec<(EntityId, ParticleEmitterSettings)>,
    allows_preview: bool,
    preview: Option<(EntityId, u64)>,
    bursts: Option<Box<BurstTrack>>,
    billboards: Vec<Billboard>,
}

struct Billboard {
    center: Vec4,
    world: Vec3,
    half_world: f32,
    half_size: Vec2,
    color: [f32; 4],
    depth: f32,
    order: usize,
}

impl SceneRenderer {
    /// Sample one enabled, visible emitter at an independent tick in the authored view.
    pub fn set_particle_preview(&mut self, preview: Option<(&str, u64)>) -> bool {
        let Some(particles) = &mut self.particles else {
            return preview.is_none();
        };
        particles.preview = None;
        let Some((id, tick)) = preview else {
            return true;
        };
        let Some(geometry) = self
            .authored_geometry
            .as_ref()
            .filter(|_| particles.allows_preview)
        else {
            return false;
        };
        let Some(&(entity, _)) = particles
            .emitters
            .iter()
            .find(|(entity, _)| geometry.name(*entity) == Some(id))
        else {
            return false;
        };
        particles.preview = Some((entity, tick));
        true
    }
}

impl ParticleScene {
    pub fn new(
        scene: &EntityScene,
        ids: &HashMap<EntityId, String>,
        hidden: &HashSet<&str>,
        entity_burst_capacity: usize,
        allows_preview: bool,
    ) -> Result<Option<Self>> {
        let emitters = scene
            .particle_emitters
            .iter()
            .filter(|(id, settings)| settings.enabled && !hidden.contains(id.as_str()))
            .map(|(authored, settings)| {
                let entity = ids
                    .iter()
                    .find_map(|(&entity, id)| (id == authored).then_some(entity))
                    .with_context(|| format!("missing particle emitter entity {authored:?}"))?;
                Ok((entity, *settings))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(
            (!emitters.is_empty() || entity_burst_capacity != 0).then(|| Self {
                emitters,
                allows_preview,
                preview: None,
                bursts: None,
                billboards: Vec::with_capacity(
                    scene.particle_vertex_budget() / QUAD_VERTICES + entity_burst_capacity,
                ),
            }),
        )
    }

    pub(super) fn for_animation(scene: &SkinnedScene) -> Option<Self> {
        let track = BurstTrack::new(scene)?;
        Some(Self {
            billboards: Vec::with_capacity(track.capacity()),
            emitters: Vec::new(),
            allows_preview: false,
            preview: None,
            bursts: Some(Box::new(track)),
        })
    }

    pub(super) fn bursts(&self) -> Option<&BurstTrack> {
        self.bursts.as_deref()
    }

    pub(super) fn bursts_mut(&mut self) -> Option<&mut BurstTrack> {
        self.bursts.as_deref_mut()
    }

    pub(super) fn has_emitters(&self) -> bool {
        !self.emitters.is_empty()
    }

    pub fn append(
        &mut self,
        sources: (&Runtime, &EntityEventTracks),
        time: (u64, f64),
        view: View,
        vertices: &mut Vec<Vertex>,
        ranges: &mut Vec<SurfaceRange>,
        blend_order: &mut Vec<(usize, f32)>,
    ) {
        self.collect(sources, time, view, false);
        self.billboards.sort_unstable_by(|a, b| {
            b.depth
                .total_cmp(&a.depth)
                .then_with(|| a.order.cmp(&b.order))
        });
        self.append_billboards(vertices, ranges, blend_order, None);
    }

    pub fn append_hdr(
        &mut self,
        sources: (&Runtime, &EntityEventTracks),
        time: (u64, f64),
        view: View,
        mesh: &mut LightingMesh,
    ) {
        self.collect(sources, time, view, true);
        let axes = [view.clip.row(0), view.clip.row(1)].map(|row| row.truncate().normalize());
        self.append_billboards(
            &mut mesh.vertices,
            &mut mesh.ranges,
            &mut mesh.blend_order,
            Some(axes),
        );
        if !self.billboards.is_empty() {
            mesh.sort_transparency();
        }
    }

    fn collect(
        &mut self,
        (runtime, entity_events): (&Runtime, &EntityEventTracks),
        (tick, seconds): (u64, f64),
        view: View,
        hdr: bool,
    ) {
        // A camera-facing plane shifts clip X/Y without changing its depth or W.
        let scale = Vec2::new(
            view.clip.row(0).truncate().length(),
            view.clip.row(1).truncate().length(),
        ) * 0.5;
        self.billboards.clear();
        let mut add = |Particle {
                           position: world,
                           size,
                           color,
                       }| {
            let center = view.clip * world.extend(1.0);
            let half_size = scale * size;
            if color[3] <= 0.0
                || center.z < 0.0
                || center.z > center.w
                || center.x.abs() > center.w + half_size.x
                || center.y.abs() > center.w + half_size.y
            {
                return;
            }
            let depth = if hdr {
                view.view_depth.dot(world.extend(1.0))
            } else if view.orthographic {
                -center.z
            } else {
                center.w
            };
            self.billboards.push(Billboard {
                center,
                world,
                half_world: size * 0.5,
                half_size,
                color,
                depth,
                order: self.billboards.len(),
            });
        };
        for &(entity, settings) in &self.emitters {
            if let Some(model) = runtime.extracted_transform(entity) {
                let sample_tick = self
                    .preview
                    .filter(|(selected, _)| *selected == entity)
                    .map_or(tick, |(_, tick)| tick);
                for mut particle in settings.samples(sample_tick) {
                    particle.position = model.transform_point3(particle.position);
                    add(particle);
                }
            }
        }
        if let Some(bursts) = &self.bursts {
            bursts.samples(seconds).for_each(&mut add);
        }
        entity_events.samples(seconds).for_each(add);
    }

    fn append_billboards(
        &self,
        vertices: &mut Vec<Vertex>,
        ranges: &mut Vec<SurfaceRange>,
        blend_order: &mut Vec<(usize, f32)>,
        axes: Option<[Vec3; 2]>,
    ) {
        for billboard in &self.billboards {
            let start = vertices.len() as u32;
            billboard.append(vertices, axes);
            blend_order.push((ranges.len(), billboard.depth));
            ranges.push(SurfaceRange {
                start,
                end: vertices.len() as u32,
                kind: SurfaceKind::Particle,
                separate_uvs: false,
                indexed_solid: false,
            });
        }
    }
}

impl Billboard {
    fn append(&self, vertices: &mut Vec<Vertex>, axes: Option<[Vec3; 2]>) {
        let corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        for index in [0, 1, 2, 0, 2, 3] {
            let uv = corners[index];
            let corner = Vec2::from_array(uv) * 2.0 - Vec2::ONE;
            let offset = corner * self.half_size;
            let normal_roughness = axes.map_or([0.0; 4], |[right, up]| {
                (self.world + (right * corner.x + up * corner.y) * self.half_world)
                    .extend(0.0)
                    .to_array()
            });
            vertices.push(Vertex {
                clip_position: (self.center + offset.extend(0.0).extend(0.0)).to_array(),
                color: self.color,
                uv,
                normal_roughness,
                ..Vertex::default()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use zeph_rhi::Extent;

    use crate::{
        EntityEditorState, HdrSettings, Project,
        editing::{EditCommand, EditSession},
    };

    use super::*;

    const SCENE: &str = "particle-foundry";
    const SIZE: Extent = Extent {
        width: 960,
        height: 600,
    };

    type Samples = Vec<(Vec4, Vec2, [f32; 4])>;

    fn samples(renderer: &SceneRenderer) -> (Samples, Samples) {
        renderer
            .particles
            .as_ref()
            .unwrap()
            .billboards
            .iter()
            .map(|billboard| (billboard.center, billboard.half_size, billboard.color))
            .partition(|(_, _, color)| color[0] > color[2])
    }

    fn foundry() -> Result<EditSession> {
        EditSession::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))
    }

    fn render(
        renderer: &mut SceneRenderer,
        project: &Project,
        elapsed: Duration,
        hdr: bool,
    ) -> Result<(Samples, Samples)> {
        let frame = renderer.frame_at_current_pose(project, SIZE, elapsed)?;
        assert_eq!(frame.lighting.is_some(), hdr);
        let count = frame.particle_count();
        let particles = samples(renderer);
        assert_eq!(count, particles.0.len() + particles.1.len());
        Ok(particles)
    }

    #[test]
    fn selected_particle_preview_uses_an_independent_sample_in_hdr_and_ldr() -> Result<()> {
        let mut session = foundry()?;
        let index = session.project().scene_index(Some(SCENE))?;
        for hdr in [false, true] {
            if hdr {
                session.execute(EditCommand::SetEntityHdr {
                    scene: SCENE.into(),
                    hdr: Some(Box::new(HdrSettings::default())),
                })?;
            }
            let project = session.project();
            let mut authored = SceneRenderer::authored(project, index)?;
            let mut reference = SceneRenderer::authored(project, index)?;
            let elapsed = Duration::from_millis(50);
            let baseline = render(&mut authored, project, elapsed, hdr)?;
            let at_preview_tick = render(&mut reference, project, Duration::from_millis(100), hdr)?;
            assert!(!baseline.0.is_empty() && !baseline.1.is_empty());
            assert_ne!(baseline.0, at_preview_tick.0);
            assert_ne!(baseline.1, at_preview_tick.1);
            let poses = |renderer: &SceneRenderer| {
                renderer
                    .authored_translations()
                    .map(|(name, pose)| (name.to_owned(), pose))
                    .collect::<Vec<_>>()
            };
            let baseline_poses = poses(&authored);

            assert!(authored.set_particle_preview(Some(("hot-emitter", 6))));
            let expected = (at_preview_tick.0, baseline.1.clone());
            assert_eq!(render(&mut authored, project, elapsed, hdr)?, expected);
            assert_eq!(authored.simulation_elapsed(), elapsed);
            assert_eq!(
                authored
                    .runtime
                    .as_ref()
                    .unwrap()
                    .with_render_world(|world| world.tick()),
                3
            );
            assert_eq!(poses(&authored), baseline_poses);

            assert!(authored.set_particle_preview(Some(("cool-emitter", 6))));
            assert_eq!(
                render(&mut authored, project, elapsed, hdr)?,
                (baseline.0.clone(), at_preview_tick.1)
            );
            assert!(authored.set_particle_preview(None));
            assert_eq!(render(&mut authored, project, elapsed, hdr)?, baseline);
            assert!(authored.set_particle_preview(Some(("hot-emitter", 6))));
            assert!(!authored.set_particle_preview(Some(("missing", 6))));
            assert_eq!(render(&mut authored, project, elapsed, hdr)?, baseline);
        }
        Ok(())
    }

    #[test]
    fn particle_preview_rejects_disabled_hidden_and_play_emitters() -> Result<()> {
        let session = foundry()?;
        let project = session.project();
        let index = project.scene_index(Some(SCENE))?;
        let mut draft = project.scenes[index].entities().unwrap().clone();
        draft
            .particle_emitters
            .get_mut("hot-emitter")
            .unwrap()
            .enabled = false;
        let mut disabled = SceneRenderer::preview_entities(project, index, &draft)?;
        assert!(disabled.set_particle_preview(Some(("cool-emitter", 6))));
        assert!(!disabled.set_particle_preview(Some(("hot-emitter", 6))));
        assert!(disabled.particles.as_ref().unwrap().preview.is_none());

        draft
            .particle_emitters
            .get_mut("hot-emitter")
            .unwrap()
            .enabled = true;
        draft.set_editor_state(
            "hot-nozzle".into(),
            EntityEditorState {
                hidden: true,
                locked: false,
            },
        );
        let mut hidden = SceneRenderer::preview_entities(project, index, &draft)?;
        assert!(hidden.set_particle_preview(Some(("cool-emitter", 6))));
        assert!(!hidden.set_particle_preview(Some(("hot-emitter", 6))));
        assert!(hidden.particles.as_ref().unwrap().preview.is_none());

        let mut play = SceneRenderer::new(project, index)?;
        assert!(!play.set_particle_preview(Some(("hot-emitter", 6))));
        assert!(play.set_particle_preview(None));

        draft.particle_emitters.clear();
        let mut no_particles = SceneRenderer::preview_entities(project, index, &draft)?;
        assert!(!no_particles.set_particle_preview(Some(("hot-emitter", 6))));
        assert!(no_particles.set_particle_preview(None));
        Ok(())
    }
}
