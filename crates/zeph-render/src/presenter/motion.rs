use std::{
    collections::HashMap,
    mem,
    ops::Range,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use zeph_asset::{AssetId, SkinAsset};
use zeph_rhi::{AlphaMode, Extent, HdrMotion, MotionVertex, Vertex};
use zeph_scene::{EntityId, Visual};

use crate::{
    Geometry, Scene, ViewStyle,
    geometry::QUAD_VERTICES,
    material_library::SurfaceMaterial,
    materials::{self, RetainedFace},
    picking::AuthoredGeometry,
};

use super::{SceneFrame, SurfaceKind};

mod hdr;
pub(in crate::presenter) use hdr::HdrCorners;
use hdr::HdrSample;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub struct MotionHistory {
    previous: Sample,
    pending: Sample,
    ready: bool,
}

pub struct MotionFrame<'a> {
    pub vertices: &'a [MotionVertex],
    pub hdr: Option<HdrMotion<'a>>,
    pub continuous: bool,
    pub diagnostic_compatible: bool,
}

#[derive(Default)]
struct Sample {
    view: Option<View>,
    camera_shot: Option<u64>,
    camera_motion_cut: Option<(u64, usize)>,
    instances: HashMap<EntityId, InstanceSpan>,
    vertices: Vec<MotionVertex>,
    indexed_terrain: usize,
    indexed_sprites: Vec<EntityId>,
    indexed_contours: Vec<EntityId>,
    contours: HashMap<EntityId, ContourSpan>,
    corners: MotionCorners,
    hdr: HdrSample,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct View {
    extent: Extent,
    orthographic: bool,
    style: ViewStyle,
    renderer: u64,
    project: u64,
}

pub(super) fn source_id(source: &OnceLock<u64>) -> u64 {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    *source.get_or_init(|| NEXT_ID.fetch_add(1, Ordering::Relaxed))
}

pub(super) enum MotionSource {
    Visual(Visual),
    MaterialMesh { mesh: u32, material: Arc<str> },
    Skin(Arc<SkinAsset>),
    Sprite(Arc<SpriteAppearance>),
}

pub(super) struct SpriteAppearance {
    texture: AssetId,
    atlas: bool,
    uvs: [[u32; 2]; QUAD_VERTICES],
    colors: [[u32; 4]; QUAD_VERTICES],
}

struct ContourSpan {
    start: usize,
    appearance: ContourAppearance,
}

#[derive(PartialEq, Eq)]
struct ContourAppearance {
    uvs: [[u32; 2]; QUAD_VERTICES],
    color: [u32; 4],
    shape: [u32; 4],
    bounds: [u32; 4],
}

impl MotionSource {
    pub(super) fn from_visual(
        visual: Visual,
        scene: &Scene,
        materials: &[SurfaceMaterial],
        authored_skin: Option<&Arc<SkinAsset>>,
    ) -> Option<Self> {
        match visual {
            Visual::Cube | Visual::Sphere(_) | Visual::Mesh(_) => Some(Self::Visual(visual)),
            Visual::MaterialMesh { mesh, material } => Some(Self::MaterialMesh {
                mesh,
                material: Arc::clone(materials.get(material as usize)?.authored_id.as_ref()?),
            }),
            Visual::Skinned | Visual::SkinnedEntity(_) => {
                if let Some(asset) = authored_skin {
                    return Some(Self::Skin(Arc::clone(asset)));
                }
                let Geometry::Skinned(definition) = &scene.geometry else {
                    return None;
                };
                Some(Self::Skin(Arc::clone(definition.loaded.as_ref()?)))
            }
            _ => None,
        }
    }

    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Visual(old), Self::Visual(new)) => old == new,
            (
                Self::MaterialMesh {
                    mesh: old,
                    material: old_material,
                },
                Self::MaterialMesh {
                    mesh: new,
                    material: new_material,
                },
            ) => old == new && old_material == new_material,
            (Self::Skin(old), Self::Skin(new)) => Arc::ptr_eq(old, new),
            (Self::Sprite(old), Self::Sprite(new)) => Arc::ptr_eq(old, new),
            _ => false,
        }
    }
}

struct InstanceSpan {
    source: MotionSource,
    range: Range<usize>,
    corner_start: Option<usize>,
}

#[derive(Default)]
pub(super) struct MotionCorners(Vec<usize>);

impl MotionCorners {
    pub(super) fn append(&mut self, base: usize, count: usize, retained: Option<&[RetainedFace]>) {
        if let Some(faces) = retained {
            // SidedMeshView may reverse the normal, but emits each face in source order.
            self.0.extend(faces.iter().flat_map(|face| {
                let start = base + face.corner;
                start..start + 3
            }));
        } else {
            self.0.extend(base..base + count);
        }
    }
}

impl Sample {
    fn clear(&mut self) {
        self.view = None;
        self.camera_shot = None;
        self.camera_motion_cut = None;
        self.instances.clear();
        self.vertices.clear();
        self.indexed_terrain = 0;
        self.indexed_sprites.clear();
        self.indexed_contours.clear();
        self.contours.clear();
        self.corners.0.clear();
        self.hdr.clear();
    }

    fn corners(&self, start: Option<usize>, len: usize) -> impl Iterator<Item = usize> + '_ {
        let retained = start.map(|start| &self.corners.0[start..start + len]);
        (0..len).map(move |index| retained.map_or(index, |corners| corners[index]))
    }
}

impl MotionHistory {
    pub fn invalidate(&mut self) {
        self.previous.clear();
        self.begin_attempt();
    }

    /// Accept the candidate after its render succeeds.
    pub fn commit(&mut self) {
        if mem::take(&mut self.ready) {
            mem::swap(&mut self.previous, &mut self.pending);
        }
    }

    pub(super) fn begin_attempt(&mut self) {
        self.pending.clear();
        self.ready = false;
    }

    pub(super) fn use_camera_shot(&mut self, start: Option<u64>) {
        self.pending.camera_shot = start;
    }

    pub(super) fn use_camera_motion_cut(&mut self, cut: Option<(u64, usize)>) {
        self.pending.camera_motion_cut = cut;
    }

    pub(super) fn begin_view(
        &mut self,
        extent: Extent,
        camera: materials::View,
        renderer: u64,
        project: u64,
    ) {
        self.pending.view = Some(View {
            extent,
            orthographic: camera.orthographic,
            style: camera.style,
            renderer,
            project,
        });
    }

    pub(super) fn remap_authored(
        &mut self,
        previous: &AuthoredGeometry,
        next: &AuthoredGeometry,
        old_source: u64,
        new_source: u64,
        retains_terrain: bool,
    ) {
        self.begin_attempt();
        let Some(view) = &mut self.previous.view else {
            return;
        };
        if view.renderer != old_source {
            self.invalidate();
            return;
        }
        view.renderer = new_source;
        let next_ids: HashMap<_, _> = next.entities().map(|(entity, id)| (id, entity)).collect();
        for (old_entity, id) in previous.entities() {
            if let Some(&next_entity) = next_ids.get(id) {
                if let Some(span) = self.previous.instances.remove(&old_entity) {
                    self.pending.instances.insert(next_entity, span);
                }
                if let Some(span) = self.previous.hdr.instances.remove(&old_entity) {
                    self.pending.hdr.instances.insert(next_entity, span);
                }
            }
        }
        mem::swap(&mut self.previous.instances, &mut self.pending.instances);
        mem::swap(
            &mut self.previous.hdr.instances,
            &mut self.pending.hdr.instances,
        );
        if !retains_terrain {
            self.previous.hdr.terrain_count = 0;
        }
    }

    pub(super) fn corners(&mut self) -> &mut MotionCorners {
        &mut self.pending.corners
    }

    pub(super) fn corner_count(&self) -> usize {
        self.pending.corners.0.len()
    }

    pub(super) fn record(
        &mut self,
        entity: EntityId,
        source: MotionSource,
        start: usize,
        corner_start: usize,
        vertices: &[Vertex],
    ) {
        if vertices.is_empty() || start != self.pending.vertices.len() {
            return;
        }
        if !vertices
            .iter()
            .all(|vertex| vertex.clip_position.iter().all(|value| value.is_finite()))
        {
            return;
        }
        let range = start..start + vertices.len();
        let corner_start = (corner_start != self.corner_count()).then_some(corner_start);
        debug_assert!(corner_start.is_none_or(|first| first + range.len() == self.corner_count()));
        let previous = self
            .compatible()
            .then(|| self.previous.instances.get(&entity))
            .flatten()
            .filter(|span| span.source.matches(&source));
        let mut previous = previous
            .into_iter()
            .flat_map(|span| {
                self.previous
                    .corners(span.corner_start, span.range.len())
                    .zip(&self.previous.vertices[span.range.clone()])
            })
            .peekable();
        let corners = corner_start.map(|start| &self.pending.corners.0[start..]);
        self.pending
            .vertices
            .extend(vertices.iter().enumerate().map(|(index, vertex)| {
                let corner = corners.map_or(index, |corners| corners[index]);
                while previous
                    .peek()
                    .is_some_and(|(previous, _)| *previous < corner)
                {
                    previous.next();
                }
                let old = previous.next_if(|(previous, _)| *previous == corner);
                let current_clip = vertex.clip_position;
                MotionVertex {
                    current_clip,
                    previous_clip: old.map_or(current_clip, |(_, old)| old.current_clip),
                    history_valid: u32::from(old.is_some()),
                }
            }));
        self.pending.instances.insert(
            entity,
            InstanceSpan {
                source,
                range,
                corner_start,
            },
        );
    }

    fn compatible(&self) -> bool {
        self.pending.view.is_some()
            && self.previous.view == self.pending.view
            && self.previous.camera_shot == self.pending.camera_shot
            && self.previous.camera_motion_cut == self.pending.camera_motion_cut
            && self.previous.hdr.clip.is_some() == self.pending.hdr.clip.is_some()
    }

    pub(super) fn record_unpaired(&mut self, start: usize, vertices: &[Vertex]) {
        if self.pending.vertices.len() == start {
            self.pending
                .vertices
                .extend(vertices.iter().map(|vertex| MotionVertex {
                    current_clip: vertex.clip_position,
                    previous_clip: vertex.clip_position,
                    history_valid: 0,
                }));
        }
    }

    pub(super) fn record_unpaired_until(&mut self, vertices: &[Vertex]) {
        let start = self.pending.vertices.len();
        self.record_unpaired(start, &vertices[start..]);
    }

    pub(super) fn record_indexed_terrain(&mut self, vertices: &[Vertex]) {
        let terrain = vertices.len();
        let previous = (self.compatible() && self.previous.indexed_terrain == terrain)
            .then(|| &self.previous.vertices[..terrain]);
        self.pending.indexed_terrain = terrain;
        self.pending
            .vertices
            .extend(vertices.iter().enumerate().map(|(index, vertex)| {
                let current_clip = vertex.clip_position;
                MotionVertex {
                    current_clip,
                    previous_clip: previous.map_or(current_clip, |old| old[index].current_clip),
                    history_valid: u32::from(previous.is_some()),
                }
            }));
    }

    pub(super) fn record_indexed_sprite(
        &mut self,
        entity: EntityId,
        (texture, atlas): (&AssetId, bool),
        start: usize,
        vertices: &[Vertex; QUAD_VERTICES],
    ) {
        let uvs = vertices.map(|vertex| vertex.uv.map(f32::to_bits));
        let colors = vertices.map(|vertex| vertex.color.map(f32::to_bits));
        let appearance = self
            .previous
            .instances
            .get(&entity)
            .and_then(|span| {
                let MotionSource::Sprite(appearance) = &span.source else {
                    return None;
                };
                (appearance.texture == *texture
                    && appearance.atlas == atlas
                    && appearance.uvs == uvs
                    && appearance.colors == colors)
                    .then(|| Arc::clone(appearance))
            })
            .unwrap_or_else(|| {
                Arc::new(SpriteAppearance {
                    texture: texture.clone(),
                    atlas,
                    uvs,
                    colors,
                })
            });
        self.pending.indexed_sprites.push(entity);
        self.record(
            entity,
            MotionSource::Sprite(appearance),
            start,
            self.corner_count(),
            vertices,
        );
        // A rejected clip sample still occupies its draw range.
        self.record_unpaired(start, vertices);
    }

    pub(super) fn record_indexed_contour(
        &mut self,
        entity: EntityId,
        start: usize,
        stream: &[Vertex],
    ) {
        self.record_unpaired_until(&stream[..start]);
        let vertices: &[Vertex; QUAD_VERTICES] = stream[start..start + QUAD_VERTICES]
            .try_into()
            .expect("entity sprite contour emits one quad");
        self.pending.indexed_contours.push(entity);
        if !vertices
            .iter()
            .all(|vertex| vertex.clip_position.iter().all(|value| value.is_finite()))
        {
            self.record_unpaired(start, vertices);
            return;
        }
        let appearance = ContourAppearance {
            uvs: vertices.map(|vertex| vertex.uv.map(f32::to_bits)),
            color: vertices[0].color.map(f32::to_bits),
            shape: vertices[0].normal_roughness.map(f32::to_bits),
            bounds: vertices[0].view_metallic.map(f32::to_bits),
        };
        // The contour and base resolve the same texture and sampler for this entity.
        let base_matches = self
            .pending
            .instances
            .get(&entity)
            .is_some_and(|span| self.pending.vertices[span.range.start].history_valid != 0);
        let previous = self
            .previous
            .contours
            .get(&entity)
            .filter(|span| base_matches && span.appearance == appearance)
            .map(|span| &self.previous.vertices[span.start..span.start + QUAD_VERTICES]);
        self.pending
            .vertices
            .extend(vertices.iter().enumerate().map(|(index, vertex)| {
                let current_clip = vertex.clip_position;
                MotionVertex {
                    current_clip,
                    previous_clip: previous.map_or(current_clip, |old| old[index].current_clip),
                    history_valid: u32::from(previous.is_some()),
                }
            }));
        self.pending
            .contours
            .insert(entity, ContourSpan { start, appearance });
    }

    fn indexed_sprites_match(&self) -> bool {
        self.pending.indexed_sprites == self.previous.indexed_sprites
            && self.pending.indexed_sprites.iter().all(|entity| {
                self.pending
                    .instances
                    .get(entity)
                    .is_some_and(|span| self.pending.vertices[span.range.start].history_valid != 0)
            })
    }

    fn indexed_contours_match(&self) -> bool {
        self.pending.indexed_contours == self.previous.indexed_contours
            && self.pending.indexed_contours.iter().all(|entity| {
                self.pending
                    .contours
                    .get(entity)
                    .is_some_and(|span| self.pending.vertices[span.start].history_valid != 0)
            })
    }

    pub(super) fn finish(&mut self, frame: &SceneFrame<'_>) -> Option<MotionFrame<'_>> {
        if self.pending.hdr.clip.is_some() {
            if !self.pending.hdr.covers(frame) {
                self.invalidate();
                return None;
            }
            self.ready = true;
            return Some(MotionFrame {
                vertices: &[],
                hdr: Some(self.pending.hdr.frame()),
                continuous: self.compatible(),
                diagnostic_compatible: false,
            });
        }
        if frame.visibility.is_some()
            && self.pending.view.is_some()
            && self.pending.vertices.len() == frame.vertices.len()
        {
            self.ready = true;
            return Some(MotionFrame {
                vertices: &self.pending.vertices,
                hdr: None,
                continuous: self.compatible()
                    && self.indexed_sprites_match()
                    && self.indexed_contours_match(),
                diagnostic_compatible: false,
            });
        }
        if self.pending.view.is_none()
            || frame.vertices.is_empty()
            || self.pending.vertices.len() != frame.vertices.len()
            || frame.textured_start as usize != frame.vertices.len()
            || frame.screen_overlay_start.is_some()
            || frame.surface_ranges.iter().any(|range| {
                !matches!(
                    range.kind,
                    SurfaceKind::Material(_) | SurfaceKind::MeshOutline
                )
            })
        {
            self.invalidate();
            return None;
        }
        self.ready = true;
        let diagnostic_compatible =
            frame.surface_ranges.iter().all(|range| {
                let SurfaceKind::Material(index) = range.kind else {
                    return false;
                };
                let material = &frame.materials[index].definition;
                material.alpha_mode == AlphaMode::Opaque && material.texture_ids().next().is_none()
            }) && frame.vertices.iter().all(|vertex| vertex.color[3] == 1.0);
        Some(MotionFrame {
            vertices: &self.pending.vertices,
            hdr: None,
            continuous: self.compatible(),
            diagnostic_compatible,
        })
    }
}
