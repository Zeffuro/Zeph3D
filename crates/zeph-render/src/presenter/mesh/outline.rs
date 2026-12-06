use std::collections::{HashMap, hash_map::Entry};

use anyhow::Result;
use glam::{Mat4, Vec3};
use zeph_asset::{Mesh, MeshSidedness};
use zeph_rhi::{AlphaMode, Extent, MAX_VERTICES, Vertex};
use zeph_scene::{DrawInstance, EntityId, Runtime, Visual};

use crate::{Project, ViewStyle, components::Outline, geometry, materials};

use super::{MeshSurfaces, SurfaceKind, SurfaceRange};
use crate::presenter::MotionHistory;

#[derive(Default)]
pub(super) struct Outlines {
    settings: HashMap<EntityId, Outline>,
    hover_count: usize,
    always_visible_count: usize,
    has_script: bool,
    hovered: Option<EntityId>,
    sprite_masks: HashMap<zeph_asset::AssetId, crate::hybrid::SpriteTexture>,
    meshes: HashMap<u32, Option<Hull>>,
}

impl MeshSurfaces {
    pub(crate) fn register_hover_sprite(
        &mut self,
        project: &Project,
        slot: u32,
    ) -> anyhow::Result<()> {
        let appearance = self.sprites[slot as usize]
            .as_ref()
            .expect("registered hover sprite");
        cache_sprite_pointer_masks(
            &mut self.outlines.sprite_masks,
            project,
            appearance.texture_ids(),
        )
    }

    pub(in crate::presenter) fn prepare_sprite_pointer_masks(
        &mut self,
        project: &Project,
    ) -> Result<()> {
        cache_sprite_pointer_masks(
            &mut self.outlines.sprite_masks,
            project,
            self.sprites
                .iter()
                .flatten()
                .flat_map(super::EntitySprite::texture_ids),
        )
    }

    pub(in crate::presenter) fn hover_sprite_mask(
        &self,
        id: EntityId,
        slot: u32,
    ) -> Option<&crate::hybrid::SpriteTexture> {
        let (_, sprite) = self.sprite_appearance(slot as usize, id).ok()?;
        let (texture, _) = sprite.current_texture();
        self.outlines.sprite_masks.get(texture)
    }

    fn remember_outline(&mut self, entity: EntityId, outline: Outline) {
        let outlines = &mut self.outlines;
        if let Some(old) = outlines.settings.insert(entity, outline) {
            outlines.hover_count -= usize::from(old.enabled && old.on_hover);
            outlines.always_visible_count -= usize::from(old.enabled && !old.on_hover);
        }
        outlines.hover_count += usize::from(outline.enabled && outline.on_hover);
        outlines.always_visible_count += usize::from(outline.enabled && !outline.on_hover);
        if outlines.hovered == Some(entity) && !(outline.enabled && outline.on_hover) {
            outlines.hovered = None;
        }
    }

    pub(in crate::presenter) fn sync_script_outlines(&mut self, runtime: Option<&mut Runtime>) {
        if self.outlines.has_script
            && let Some(runtime) = runtime
        {
            runtime.drain_script_outline_changes(|id, style| self.remember_outline(id, style));
        }
    }

    pub(in crate::presenter) fn outline_for_entity(&self, entity: EntityId) -> Option<Outline> {
        self.outlines
            .settings
            .get(&entity)
            .copied()
            .filter(|outline| {
                outline.enabled && (!outline.on_hover || self.outlines.hovered == Some(entity))
            })
    }

    pub(in crate::presenter) fn uses_hover_outlines(&self) -> bool {
        self.outlines.hover_count != 0
    }

    pub(in crate::presenter) fn set_hovered_outline(&mut self, entity: Option<EntityId>) -> bool {
        let next = entity.filter(|id| {
            self.outlines
                .settings
                .get(id)
                .is_some_and(|o| o.enabled && o.on_hover)
        });
        std::mem::replace(&mut self.outlines.hovered, next) != next
    }

    pub(crate) fn bind_outline(&mut self, entity: EntityId, outline: Outline, scripted: bool) {
        self.remember_outline(entity, outline);
        self.outlines.has_script |= scripted;
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn retire_spawned_outline(&mut self, entity: EntityId) {
        let outlines = &mut self.outlines;
        if let Some(old) = outlines.settings.remove(&entity) {
            outlines.hover_count -= usize::from(old.enabled && old.on_hover);
            outlines.always_visible_count -= usize::from(old.enabled && !old.on_hover);
        }
        if outlines.hovered == Some(entity) {
            outlines.hovered = None;
        }
    }

    pub(crate) fn prepare_outline(&mut self, project: &Project, visual: Visual) -> bool {
        let mesh = match visual {
            Visual::Cube | Visual::Sprite(_) | Visual::SkinnedEntity(_) => return true,
            Visual::Mesh(mesh) => {
                if project.meshes[mesh as usize]
                    .imported_materials()
                    .is_some_and(|imported| {
                        imported.materials.iter().any(|material| {
                            material.alpha_mode != zeph_asset::ImportedAlphaMode::Opaque
                        })
                    })
                {
                    return false;
                }
                mesh
            }
            Visual::MaterialMesh { mesh, material }
                if self.materials[material as usize].definition.alpha_mode == AlphaMode::Opaque =>
            {
                mesh
            }
            _ => return false,
        };
        let meshes = &mut self.outlines.meshes;
        if meshes
            .entry(mesh)
            .or_insert_with(|| Hull::new(&project.meshes[mesh as usize]))
            .is_none()
        {
            return false;
        }
        if let Some(lods) = project.mesh_lods.get(mesh as usize) {
            for level in lods.meshes() {
                meshes
                    .entry(level)
                    .or_insert_with(|| Hull::new(&project.meshes[level as usize]));
            }
        }
        true
    }

    pub(in crate::presenter) fn has_outlines(&self) -> bool {
        self.outlines.always_visible_count != 0 || self.outlines.hovered.is_some()
    }

    pub(in crate::presenter) fn insert_outlines<'a>(
        &self,
        project: &Project,
        world: (&Runtime, impl IntoIterator<Item = &'a DrawInstance>),
        camera: (materials::View, Extent),
        indexed: Option<(bool, Option<&mut MotionHistory>)>,
        output: (&mut Vec<Vertex>, &mut Vec<SurfaceRange>, usize),
        mut skin: impl FnMut(&DrawInstance, Outline, &mut Vec<Vertex>) -> Result<()>,
    ) -> Result<usize> {
        let (view, extent) = camera;
        if view.style != ViewStyle::Standard || !self.has_outlines() {
            return Ok(0);
        }
        let (runtime, instances) = world;
        let (vertices, ranges, insert_at) = output;
        let (indexed_source_coordinates, mut motion) = indexed
            .map_or((None, None), |(coordinates, motion)| {
                (Some(coordinates), motion)
            });
        let before = vertices.len();
        let shift = (before - insert_at) as u32;
        let mut lod = Vec::new();
        for instance in instances {
            let Some(outline) = self.outline_for_entity(instance.entity) else {
                continue;
            };
            if matches!(instance.visual, Visual::SkinnedEntity(_)) {
                let start = vertices.len() as u32;
                skin(instance, outline, vertices)?;
                let end = vertices.len() as u32;
                if end > start {
                    ranges.push(SurfaceRange {
                        start: start - shift,
                        end: end - shift,
                        kind: SurfaceKind::MeshOutline,
                        separate_uvs: false,
                        indexed_solid: false,
                    });
                }
                continue;
            }
            let rendered =
                super::super::mesh_lod::select(project, *instance, view.clip, extent, &mut lod);
            // Indexed LOD selection is GPU-side and may choose a different surface.
            if indexed_source_coordinates.is_some() && !lod.is_empty() {
                lod.clear();
                continue;
            }
            lod.clear();
            if let Some(mut range) = self.append_outline(
                project,
                &rendered,
                view,
                runtime,
                indexed_source_coordinates.unwrap_or(false),
                vertices,
            ) {
                if matches!(range.kind, SurfaceKind::EntitySprite(_))
                    && let Some(history) = motion.as_deref_mut()
                {
                    debug_assert_eq!(shift, 0);
                    history.record_indexed_contour(instance.entity, range.start as usize, vertices);
                }
                range.start -= shift;
                range.end -= shift;
                ranges.push(range);
            }
        }
        let added = vertices.len() - before;
        if added != 0 && shift != 0 {
            vertices[insert_at..].rotate_right(added);
        }
        Ok(added)
    }

    fn append_outline(
        &self,
        project: &Project,
        instance: &DrawInstance,
        view: materials::View,
        runtime: &zeph_scene::Runtime,
        source_coordinates: bool,
        vertices: &mut Vec<Vertex>,
    ) -> Option<SurfaceRange> {
        let outline = self.outline_for_entity(instance.entity)?;
        let start = vertices.len();
        let kind = match instance.visual {
            Visual::Sprite(slot) => {
                if start + geometry::QUAD_VERTICES > MAX_VERTICES {
                    return None;
                }
                let (slot, sprite) = self
                    .sprite_appearance(slot as usize, instance.entity)
                    .ok()?;
                sprite.append_outline(project, instance, view, runtime, outline, vertices)?;
                SurfaceKind::EntitySprite(slot)
            }
            Visual::Cube => {
                let points = geometry::CUBE_CORNERS.map(Vec3::from_array);
                let model = instance.transform;
                let width = outline.width * 0.01;
                for face in geometry::CUBE_FACES {
                    for triangle in geometry::QUAD_INDICES.as_chunks::<3>().0 {
                        let positions = triangle.map(|index| {
                            let point = points[face[index]];
                            point + point.normalize() * width
                        });
                        back_face(view, model, positions, outline.rgba(), vertices);
                    }
                }
                SurfaceKind::MeshOutline
            }
            Visual::Mesh(mesh) | Visual::MaterialMesh { mesh, .. } => {
                let hull = self.outlines.meshes.get(&mesh)?.as_ref()?;
                hull.append(
                    view,
                    instance.transform,
                    outline,
                    source_coordinates,
                    vertices,
                );
                SurfaceKind::MeshOutline
            }
            _ => return None,
        };
        if start == vertices.len() || vertices.len() > MAX_VERTICES {
            vertices.truncate(start);
            return None;
        }
        Some(SurfaceRange {
            start: start as u32,
            end: vertices.len() as u32,
            kind,
            separate_uvs: false,
            indexed_solid: false,
        })
    }
}

fn cache_sprite_pointer_masks<'a>(
    masks: &mut HashMap<zeph_asset::AssetId, crate::hybrid::SpriteTexture>,
    project: &Project,
    textures: impl Iterator<Item = &'a zeph_asset::AssetId>,
) -> Result<()> {
    for texture in textures {
        if let Entry::Vacant(entry) = masks.entry(texture.clone())
            && let Some(source) = project.textures.get(texture)
        {
            entry.insert(crate::hybrid::SpriteTexture::with_alpha_cutoff(
                source, 128,
            )?);
        }
    }
    Ok(())
}

struct Hull {
    positions: Vec<Vec3>,
    normals: Vec<Vec3>,
    triangles: Vec<[usize; 3]>,
    center: Vec3,
    scale: f32,
}

impl Hull {
    fn new(mesh: &Mesh) -> Option<Self> {
        let corner_count = mesh
            .primitives()
            .iter()
            .map(|p| p.indices.len())
            .sum::<usize>();
        if corner_count > MAX_VERTICES
            || mesh
                .primitives()
                .iter()
                .any(|primitive| primitive.sidedness == MeshSidedness::Double)
        {
            return None;
        }
        let (center, scale) = materials::mesh_normalization(mesh);
        let mut positions = Vec::new();
        let mut normals = Vec::new();
        let mut welded = HashMap::new();
        let mut edges = HashMap::new();
        let mut triangles = Vec::with_capacity(corner_count / 3);
        let mut signed_volume = 0.0;
        for primitive in mesh.primitives() {
            for indices in primitive.indices.as_chunks::<3>().0 {
                let triangle = indices.map(|index| {
                    let position = primitive.vertices[index as usize].position;
                    let key = position.map(|axis| if axis == 0.0 { 0 } else { axis.to_bits() });
                    *welded.entry(key).or_insert_with(|| {
                        positions.push(Vec3::from_array(position));
                        normals.push(Vec3::ZERO);
                        positions.len() - 1
                    })
                });
                let [a, b, c] = triangle.map(|index| positions[index]);
                let normal = ((b - a) * scale).cross((c - a) * scale).normalize_or_zero();
                if normal == Vec3::ZERO {
                    continue;
                }
                let [a, b, c] = [a, b, c].map(|point| ((point - center) * scale).as_dvec3());
                signed_volume += a.dot(b.cross(c));
                for corner in 0..3 {
                    let from = triangle[corner];
                    let to = triangle[(corner + 1) % 3];
                    let other = triangle[(corner + 2) % 3];
                    let angle = ((positions[to] - positions[from]) * scale)
                        .angle_between((positions[other] - positions[from]) * scale);
                    normals[from] += normal * angle;
                    let edge = (from.min(to), from.max(to));
                    match edges.entry(edge) {
                        Entry::Vacant(slot) => {
                            slot.insert(Some(from < to));
                        }
                        Entry::Occupied(mut slot) if *slot.get() == Some(from > to) => {
                            slot.insert(None);
                        }
                        _ => return None,
                    }
                }
                triangles.push(triangle);
            }
        }
        if signed_volume <= 0.0 || edges.values().any(Option::is_some) {
            return None;
        }
        for normal in &mut normals {
            *normal = normal.normalize_or_zero();
        }
        Some(Self {
            positions,
            normals,
            triangles,
            center,
            scale,
        })
    }

    fn append(
        &self,
        view: materials::View,
        model: Mat4,
        outline: Outline,
        source_coordinates: bool,
        vertices: &mut Vec<Vertex>,
    ) {
        let width = outline.width * 0.01;
        for triangle in &self.triangles {
            let positions = triangle.map(|index| {
                if source_coordinates {
                    self.positions[index] + self.normals[index] * (width / self.scale)
                } else {
                    (self.positions[index] - self.center) * self.scale + self.normals[index] * width
                }
            });
            back_face(view, model, positions, outline.rgba(), vertices);
        }
    }
}

fn back_face(
    view: materials::View,
    model: Mat4,
    positions: [Vec3; 3],
    color: [f32; 4],
    vertices: &mut Vec<Vertex>,
) {
    let world = positions.map(|point| model.transform_point3(point));
    if view.front_face(world) == (model.determinant() > 0.0) {
        return;
    }
    vertices.extend(world.map(|point| Vertex {
        clip_position: (view.clip * point.extend(1.0)).to_array(),
        color,
        ..Default::default()
    }));
}
