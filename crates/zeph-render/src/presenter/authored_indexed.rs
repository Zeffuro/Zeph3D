use std::{
    collections::{HashMap, hash_map::Entry},
    ops::Range,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use glam::{Mat3, Mat4, Vec3};
use zeph_asset::{MeshMaterial, MeshSidedness, MeshVertex};
use zeph_rhi::{
    AuthoredVertexStream, MAX_AUTHORED_DRAW_COUNT, MAX_AUTHORED_GROUPS, MAX_AUTHORED_INDEX_COUNT,
    MAX_RESIDENT_VISIBILITY_INSTANCES, MaterialUvVertex, ResidentVisibilityInstances,
    VisibilityInstance, VisibilityMaterialVertex, VisibilityMesh,
};
use zeph_scene::{DrawInstance, EntityId, Visual};

use crate::{
    AuthoredMaterial, EntityScene, Project, components::FoliageWind, geometry, material_detail,
    material_library::SurfaceMaterial, materials::mesh_normalization,
};

use super::{SurfaceKind, SurfaceRange};

mod decals;
mod deformation;
mod indices;
mod occlusion;
mod pick;
mod prefab;
mod prefab_skin;
mod reuse;
mod rigid;
mod rigid_batch;
mod runtime_motion;
mod shared;
mod singleton;
mod skin;
#[cfg(test)]
mod tests;
mod translation;
mod wind;

pub(super) use decals::IndexedSkinReceiver;
pub(super) use deformation::Deformation;
pub(super) use reuse::GeometryReuse;
pub(super) use skin::SkinInput;
use wind::Sway;

type Foliage = (Option<Sway>, Option<f32>);

pub(super) fn scene_foliage(scene: &EntityScene) -> HashMap<&str, Foliage> {
    scene
        .entities
        .iter()
        .filter_map(|entity| {
            let id = entity.id.as_str();
            let sway = entity
                .components
                .foliage_wind()
                .map(|wind| Sway::new(wind, id));
            let distance = entity
                .components
                .foliage_density()
                .and_then(|density| density.distance_limit(id));
            (sway.is_some() || distance.is_some()).then_some((id, (sway, distance)))
        })
        .collect()
}

pub(crate) struct AuthoredIndexed {
    pub(super) mesh: VisibilityMesh,
    pub(super) instances: ResidentVisibilityInstances,
    pub(super) materials: Vec<SurfaceMaterial>,
    pub(super) ranges: Vec<SurfaceRange>,
    pub(super) picks: Vec<IndexedPick>,
    caster_bounds: [Vec3; 2],
    wind: wind::WindMotion,
    runtime_motion: Option<runtime_motion::RuntimeMotion>,
    skins: Vec<skin::SkinPlacement>,
    skin_picks: Vec<usize>,
    rigid_bodies: Vec<rigid::RigidPlacement>,
    decal_rigid_revision: u64,
    prefabs: Option<Box<prefab::Placements>>,
    skinned_prefabs: Option<Box<prefab_skin::SkinnedPrefabs>>,
    translation: Option<translation::Translation>,
    bake: Option<reuse::Bake>,
}

pub(super) struct IndexedPick {
    pub(super) entity: EntityId,
    cube: bool,
    slot: usize,
    pub(super) indices: Range<usize>,
    geometry_center: Vec3,
    sway_extent: Vec3,
    skin: Option<usize>,
    rigid_body: Option<usize>,
}

impl AuthoredIndexed {
    pub(super) fn new(
        project: &Project,
        authored_materials: &[SurfaceMaterial],
        instances: &[DrawInstance],
        source_mesh_coordinates: bool,
        reuse: GeometryReuse<'_>,
        foliage: impl FnMut(EntityId) -> Foliage,
    ) -> Result<Self> {
        Self::with_skins(
            project,
            authored_materials,
            (instances, None, None),
            source_mesh_coordinates,
            reuse,
            foliage,
            |_| false,
        )
    }

    pub(super) fn with_skins(
        project: &Project,
        authored_materials: &[SurfaceMaterial],
        (instances, mut skin_input, prefabs_input): (
            &[DrawInstance],
            Option<SkinInput<'_>>,
            Option<&crate::entity_runtime::PrefabInstances>,
        ),
        source_mesh_coordinates: bool,
        reuse: GeometryReuse<'_>,
        mut foliage: impl FnMut(EntityId) -> Foliage,
        mut is_rotating: impl FnMut(EntityId) -> bool,
    ) -> Result<Self> {
        zeph_profile::scope!("Pack authored indexed geometry");
        ensure!(
            instances.len() <= MAX_RESIDENT_VISIBILITY_INSTANCES,
            "authored indexed scene supports up to {MAX_RESIDENT_VISIBILITY_INSTANCES} instances"
        );
        let mut batch = rigid_batch::Batch::new(&reuse, project, authored_materials, instances);
        let mut motion = batch.plan_cubes(instances, |id| (is_rotating(id), foliage(id)));
        let (previous, mut bake) = reuse.prepare(project, source_mesh_coordinates);
        let mut builder = Geometry {
            indices: indices::PackedIndices::new(previous.map(|batch| &batch.mesh)),
            ..Geometry::default()
        };
        let mut groups = Vec::<Group>::new();
        let mut by_geometry = HashMap::new();
        let mut picks = Vec::with_capacity(instances.len());
        let mut skins = Vec::new();
        let mut skin_picks = Vec::new();
        let mut rigid_bodies = Vec::new();
        let mut caster_bounds = Bounds::empty();
        for instance in instances {
            let mut skin = None;
            let mut rigid_body = None;
            let mut pose = None;
            let mut foliage_settings = (None, None);
            let group = if let Visual::SkinnedEntity(binding) = instance.visual {
                ensure!(
                    groups.len() < MAX_AUTHORED_GROUPS,
                    "too many authored indexed groups"
                );
                let input = skin_input
                    .as_mut()
                    .context("missing indexed skin sampler")?;
                let (group, placement) = builder.append_skin(
                    authored_materials,
                    input,
                    binding,
                    None,
                    instance.transform,
                )?;
                skin = Some(skins.len());
                skin_picks.push(picks.len());
                skins.push(placement);
                let index = groups.len();
                groups.push(group);
                index
            } else {
                let shape = Shape::try_from(instance.visual)?;
                let linear = Mat3::from_mat4(instance.transform);
                let rotates;
                (rotates, foliage_settings) = motion(instance);
                let fixed = !rotates && matches!(foliage_settings, (None, None));
                if fixed {
                    pose = batch.place(shape, instance.transform, &groups);
                }
                let linear = pose.map_or(linear, |pose| pose.baked);
                let key = (shape, basis_key(linear));
                let index = match by_geometry.entry((key, rotates.then_some(instance.entity))) {
                    Entry::Occupied(entry) => *entry.get(),
                    Entry::Vacant(entry) => {
                        ensure!(
                            groups.len() < MAX_AUTHORED_GROUPS,
                            "too many authored indexed groups"
                        );
                        let start = (builder.vertices.len(), builder.ranges.len());
                        let reused = previous
                            .map(|previous| {
                                builder.append_reused(previous, key, authored_materials)
                            })
                            .transpose()?
                            .flatten();
                        let group = match reused {
                            Some(group) => group,
                            None => builder.append_group(
                                project,
                                authored_materials,
                                shape,
                                linear,
                                source_mesh_coordinates,
                            )?,
                        };
                        if rotates {
                            rigid_body = Some(rigid_bodies.len());
                            rigid_bodies.push(rigid::RigidPlacement::new(
                                start.0..builder.vertices.len(),
                                linear,
                                group.center,
                                group.half_size,
                            ));
                        }
                        if let Some(bake) = &mut bake {
                            bake.record(key, start, &builder, &group);
                        }
                        let index = groups.len();
                        groups.push(group);
                        *entry.insert(index)
                    }
                };
                if fixed {
                    batch.remember(shape, linear, index);
                }
                index
            };
            let geometry = &mut groups[group];
            let (geometry_center, half_size) = pose
                .map_or((geometry.center, geometry.half_size), |pose| {
                    (pose.center, pose.half)
                });
            let center = instance.transform.w_axis.truncate() + geometry_center;
            let (sway, distance) = foliage_settings;
            let sway_extent = sway.map_or(Vec3::ZERO, |sway| sway.amplitude().abs());
            caster_bounds.include_instance(center, Vec3::splat(half_size) + sway_extent)?;
            let placement = VisibilityInstance {
                center_half_size: center.extend(half_size).to_array(),
                color: [1.0; 4],
            };
            let local = batch.insert(geometry, group, placement, pose);
            if let Some(sway) = sway {
                geometry.wind.push((local, sway));
            }
            if let Some(distance) = distance {
                geometry.distances.push((local, distance));
            }
            picks.push((
                group,
                IndexedPick {
                    entity: instance.entity,
                    cube: matches!(instance.visual, Visual::Cube),
                    slot: local,
                    indices: geometry.indices.clone(),
                    geometry_center,
                    sway_extent,
                    skin,
                    rigid_body,
                },
            ));
        }
        let prefabs = prefab::Placements::pack(
            prefabs_input,
            project,
            authored_materials,
            &mut builder,
            &mut groups,
            source_mesh_coordinates,
        )?;
        let skinned_prefabs = prefabs_input
            .is_some_and(|prefabs| {
                prefabs
                    .indexed_visuals()
                    .any(|(visual, _)| matches!(visual, Visual::SkinnedEntity(_)))
            })
            .then(|| Box::new(prefab_skin::SkinnedPrefabs::default()));
        ensure!(
            !groups.is_empty() || skinned_prefabs.is_some(),
            "authored indexed scene needs geometry"
        );
        let mut starts = Vec::with_capacity(groups.len());
        let mut next = 0;
        let mut wind_slots = Vec::new();
        let mut distance_slots = Vec::new();
        let groups = groups
            .into_iter()
            .map(|group| {
                starts.push(next);
                wind_slots.extend(
                    group
                        .wind
                        .into_iter()
                        .map(|(slot, sway)| (next + slot, sway)),
                );
                distance_slots.extend(
                    group
                        .distances
                        .into_iter()
                        .map(|(slot, distance)| (next + slot, distance)),
                );
                next += group.instances.len();
                group.instances
            })
            .collect();
        let instances = batch.finish(groups, &starts, &wind_slots)?;
        let instances = if distance_slots.is_empty() {
            instances
        } else {
            let mut distances = vec![None; instances.len()];
            for (slot, distance) in distance_slots {
                distances[slot] = Some(distance);
            }
            instances.with_camera_distances(distances)?
        };
        let wind = wind::WindMotion::new(instances.clone(), wind_slots);
        if let Some(bake) = &mut bake {
            bake.material_keys = builder.material_keys;
        }
        Ok(Self {
            mesh: if builder.draw_groups.is_empty() {
                VisibilityMesh::empty_authored()
            } else {
                builder
                    .indices
                    .into_mesh(builder.vertices, builder.draw_groups)?
            },
            instances,
            materials: builder.materials,
            ranges: builder.ranges,
            picks: picks
                .into_iter()
                .map(|(group, mut pick)| {
                    pick.slot += starts[group];
                    pick
                })
                .collect(),
            caster_bounds: [caster_bounds.min, caster_bounds.max],
            wind,
            runtime_motion: None,
            skins,
            skin_picks,
            rigid_bodies,
            decal_rigid_revision: 0,
            prefabs,
            skinned_prefabs,
            translation: None,
            bake,
        })
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(super) fn configure_prefab_packed_capacity(&self, runtime: &mut zeph_scene::Runtime) {
        use zeph_rhi::MAX_AUTHORED_VERTEX_BYTES;
        use zeph_scene::prefab_spawn::PrefabPackedBudget;

        if self.has_skinned_prefabs() {
            runtime.set_prefab_packed_capacity(PrefabPackedBudget {
                vertices: MAX_AUTHORED_VERTEX_BYTES / size_of::<VisibilityMaterialVertex>()
                    - self.mesh.material_vertex_count().unwrap_or_default(),
                indices: MAX_AUTHORED_INDEX_COUNT - self.mesh.index_count(),
                draws: MAX_AUTHORED_DRAW_COUNT - self.ranges.len(),
                groups: MAX_AUTHORED_GROUPS - self.mesh.draw_group_ends().len(),
            });
        }
    }

    pub(super) fn caster_bounds(&self) -> [Vec3; 2] {
        let [mut min, mut max] = self.caster_bounds;
        for bounds in [
            self.prefabs.as_deref().and_then(prefab::Placements::bounds),
            self.skinned_prefabs
                .as_deref()
                .and_then(prefab_skin::SkinnedPrefabs::bounds),
        ]
        .into_iter()
        .flatten()
        {
            min = min.min(bounds.min);
            max = max.max(bounds.max);
        }
        if min.is_finite() {
            [min, max]
        } else {
            [Vec3::ZERO; 2]
        }
    }

    pub(super) fn has_skins(&self) -> bool {
        !self.skins.is_empty()
    }

    pub(super) fn has_deforming_geometry(&self) -> bool {
        self.has_skins()
            || !self.rigid_bodies.is_empty()
            || self
                .skinned_prefabs
                .as_deref()
                .is_some_and(prefab_skin::SkinnedPrefabs::active)
    }

    pub(super) fn set_camera_distance_filter(&mut self, enabled: bool) -> bool {
        self.wind.set_camera_distance_filter(enabled);
        self.instances.set_camera_distance_filter(enabled)
    }

    pub(super) fn sample_wind(&mut self, elapsed: Duration) -> Result<()> {
        self.wind.sample(elapsed, &mut self.instances)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Shape {
    Cube,
    Mesh {
        index: u32,
        authored_material: Option<u32>,
    },
}

impl TryFrom<Visual> for Shape {
    type Error = anyhow::Error;

    fn try_from(visual: Visual) -> Result<Self> {
        match visual {
            Visual::Cube => Ok(Self::Cube),
            Visual::Mesh(index) => Ok(Self::Mesh {
                index,
                authored_material: None,
            }),
            Visual::MaterialMesh { mesh, material } => Ok(Self::Mesh {
                index: mesh,
                authored_material: Some(material),
            }),
            _ => bail!("unsupported visual in authored indexed geometry"),
        }
    }
}

struct Group {
    center: Vec3,
    half_size: f32,
    indices: Range<usize>,
    instances: Vec<VisibilityInstance>,
    wind: Vec<(usize, wind::Sway)>,
    distances: Vec<(usize, f32)>,
}

#[derive(Default)]
struct Geometry<'a> {
    vertices: AuthoredVertexStream,
    indices: indices::PackedIndices<'a>,
    draw_groups: Vec<Vec<u32>>,
    materials: Vec<SurfaceMaterial>,
    material_indices: HashMap<MaterialKey, usize>,
    material_keys: Vec<MaterialKey>,
    ranges: Vec<SurfaceRange>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum MaterialKey {
    Authored(u32),
    Skin(usize),
    Imported { mesh: u32, slot: u16 },
    Constant { metallic: u32, roughness: u32 },
}

impl Geometry<'_> {
    fn append_group(
        &mut self,
        project: &Project,
        authored: &[SurfaceMaterial],
        shape: Shape,
        linear: Mat3,
        source_mesh_coordinates: bool,
    ) -> Result<Group> {
        let basis = Basis::new(linear)?;
        let vertex_start = self.vertices.len();
        let index_start = self.indices.len();
        let range_start = self.ranges.len();
        match shape {
            Shape::Cube => self.append_cube(basis)?,
            Shape::Mesh {
                index,
                authored_material,
            } => {
                self.append_mesh(
                    project,
                    authored,
                    index,
                    authored_material,
                    basis,
                    source_mesh_coordinates,
                )?;
            }
        }
        self.finish_group(vertex_start, index_start, range_start)
    }

    fn finish_group(
        &mut self,
        vertex_start: usize,
        index_start: usize,
        range_start: usize,
    ) -> Result<Group> {
        self.indices.finish_group()?;
        let (center, half_size) = normalize_group(self.vertices.tail_mut(vertex_start)?)?;
        self.draw_groups.push(
            self.ranges[range_start..]
                .iter()
                .map(|range| range.end - range.start)
                .collect(),
        );
        Ok(Group {
            center,
            half_size,
            indices: index_start..self.indices.len(),
            instances: Vec::new(),
            wind: Vec::new(),
            distances: Vec::new(),
        })
    }

    fn append_mesh(
        &mut self,
        project: &Project,
        authored: &[SurfaceMaterial],
        mesh_index: u32,
        authored_slot: Option<u32>,
        basis: Basis,
        source_mesh_coordinates: bool,
    ) -> Result<()> {
        let mesh = project
            .meshes
            .get(mesh_index as usize)
            .context("missing authored indexed mesh")?;
        let (center, scale) = if source_mesh_coordinates {
            (Vec3::ZERO, 1.0)
        } else {
            mesh_normalization(mesh)
        };
        let imported = mesh
            .imported_materials()
            .filter(|_| authored_slot.is_none());
        let mut corner_base = 0;
        let mut vertex_keys = HashMap::new();
        for (index, primitive) in mesh.primitives().iter().enumerate() {
            let slot = if let Some(material) = authored_slot {
                let surface = authored
                    .get(material as usize)
                    .context("missing authored mesh material")?;
                self.material(MaterialKey::Authored(material), || {
                    SurfaceMaterial::authored(
                        surface.definition.clone(),
                        surface.authored_id.as_deref(),
                    )
                })
            } else if let Some((imported, slot)) =
                imported.and_then(|data| data.primitive_materials[index].map(|slot| (data, slot)))
            {
                self.material(
                    MaterialKey::Imported {
                        mesh: mesh_index,
                        slot,
                    },
                    || SurfaceMaterial::imported(&imported.materials[usize::from(slot)]),
                )
            } else {
                self.constant(primitive.material)
            };
            let definition = &self.materials[slot].definition;
            let sidedness = if authored_slot.is_some() {
                MeshSidedness::Legacy
            } else {
                primitive.sidedness
            };
            let material = VertexMaterial::new(definition, sidedness);
            let solid = definition.alpha_mode == zeph_rhi::AlphaMode::Opaque
                && sidedness != MeshSidedness::Front
                && definition.texture_ids().next().is_none();
            let tangents = definition.uses_normal_map().then(|| {
                let all = if authored_slot.is_some() {
                    project.tangents(mesh_index as usize)
                } else {
                    project.imported_tangents(mesh_index as usize)
                };
                &all[corner_base..corner_base + primitive.indices.len()]
            });
            let uv_sets = primitive
                .uv_sets
                .as_ref()
                .filter(|_| authored_slot.is_none());
            let start = self.prepare_draw(primitive.indices.len())?;
            vertex_keys.clear();
            for (triangle_index, triangle) in
                primitive.indices.as_chunks::<3>().0.iter().enumerate()
            {
                for corner in basis.winding {
                    let source = triangle[corner];
                    let tangent = tangents.map_or([0.0; 4], |all| all[triangle_index * 3 + corner]);
                    // Opposite UV handedness can require different vertices for one source index.
                    let key = (source, tangent.map(float_key));
                    let vertex_index = match vertex_keys.entry(key) {
                        Entry::Occupied(entry) => *entry.get(),
                        Entry::Vacant(entry) => {
                            let mut vertex = primitive.vertices[source as usize];
                            let position = (Vec3::from_array(vertex.position) - center) * scale;
                            vertex.position = position.to_array();
                            let coords = material_detail::coordinates(source, vertex.uv, uv_sets);
                            *entry.insert(
                                self.vertices
                                    .push(material.vertex(basis, vertex, tangent, coords))?,
                            )
                        }
                    };
                    self.indices.push(vertex_index);
                }
            }
            self.finish_draw(start, slot, solid);
            corner_base += primitive.indices.len();
        }
        Ok(())
    }

    fn append_cube(&mut self, basis: Basis) -> Result<()> {
        let mut source = Vec::with_capacity(geometry::CUBE_VERTICES);
        geometry::lit_cube(Mat4::IDENTITY, &mut source);
        let slot = self.constant(MeshMaterial {
            metallic: 0.0,
            roughness: 0.72,
        });
        let material = VertexMaterial::new(&self.materials[slot].definition, MeshSidedness::Legacy);
        let start = self.prepare_draw(source.len())?;
        for face in source.as_chunks::<6>().0 {
            let first = self.vertices.len() as u32;
            for corner in [0, 1, 2, 5] {
                let source = face[corner];
                let [r, g, b, _] = source.albedo_metallic;
                let vertex = MeshVertex {
                    position: source.position,
                    normal: source.normal,
                    uv: [0.0; 2],
                    color: [r, g, b, 1.0],
                };
                self.vertices.push(material.vertex(
                    basis,
                    vertex,
                    [0.0; 4],
                    MaterialUvVertex::default(),
                ))?;
            }
            for triangle in geometry::QUAD_INDICES.as_chunks::<3>().0 {
                self.indices
                    .extend(basis.winding.map(|corner| first + triangle[corner] as u32));
            }
        }
        self.finish_draw(start, slot, true);
        Ok(())
    }

    fn constant(&mut self, factors: MeshMaterial) -> usize {
        self.material(
            MaterialKey::Constant {
                metallic: float_key(factors.metallic),
                roughness: float_key(factors.roughness),
            },
            || SurfaceMaterial::constant(factors),
        )
    }

    fn material(&mut self, key: MaterialKey, surface: impl FnOnce() -> SurfaceMaterial) -> usize {
        *self.material_indices.entry(key).or_insert_with(|| {
            let index = self.materials.len();
            self.materials.push(surface());
            self.material_keys.push(key);
            index
        })
    }

    fn prepare_draw(&mut self, indices: usize) -> Result<u32> {
        ensure!(
            self.ranges.len() < MAX_AUTHORED_DRAW_COUNT,
            "too many authored indexed draws"
        );
        self.indices.reserve(indices)?;
        Ok(self.indices.len() as u32)
    }

    fn finish_draw(&mut self, start: u32, material: usize, indexed_solid: bool) {
        self.ranges.push(SurfaceRange {
            start,
            end: self.indices.len() as u32,
            kind: SurfaceKind::Material(material),
            separate_uvs: true,
            indexed_solid,
        });
    }
}

fn normalize_group(vertices: &mut [VisibilityMaterialVertex]) -> Result<(Vec3, f32)> {
    let mut bounds = Bounds::empty();
    for vertex in vertices.iter() {
        let point = Vec3::from_array(vertex.position);
        ensure!(
            point.is_finite(),
            "nonfinite authored indexed vertex position"
        );
        bounds.include(point);
    }
    let center = bounds.min + (bounds.max - bounds.min) * 0.5;
    let half = (bounds.max - center)
        .max(center - bounds.min)
        .max_element()
        .max(f32::MIN_POSITIVE);
    ensure!(
        center.is_finite() && half.is_finite(),
        "nonfinite authored indexed geometry bounds"
    );
    for vertex in vertices {
        let point = Vec3::from_array(vertex.position);
        vertex.position = ((point - center) / half)
            .clamp(Vec3::NEG_ONE, Vec3::ONE)
            .to_array();
    }
    Ok((center, half))
}

#[derive(Clone, Copy)]
struct Basis {
    linear: Mat3,
    normals: Mat3,
    handedness: f32,
    winding: [usize; 3],
}

impl Basis {
    fn new(linear: Mat3) -> Result<Self> {
        let determinant = linear.determinant();
        ensure!(
            linear.is_finite() && determinant.is_finite() && determinant != 0.0,
            "singular authored indexed transform"
        );
        let normals = linear.inverse().transpose();
        ensure!(
            normals.is_finite(),
            "nonfinite authored indexed normal transform"
        );
        let winding = if determinant < 0.0 {
            [0, 2, 1]
        } else {
            [0, 1, 2]
        };
        Ok(Self {
            linear,
            normals,
            handedness: determinant.signum(),
            winding,
        })
    }
}

struct VertexMaterial {
    color: [f32; 4],
    roughness: f32,
    emissive_occlusion: [f32; 4],
    surface: [f32; 4],
}

impl VertexMaterial {
    fn new(definition: &AuthoredMaterial, sidedness: MeshSidedness) -> Self {
        let [r, g, b] = definition.base_color;
        let [er, eg, eb] = definition.emissive;
        Self {
            color: [r, g, b, definition.opacity],
            roughness: 1.0 + definition.roughness,
            emissive_occlusion: [er, eg, eb, definition.occlusion_strength],
            surface: [
                definition.metallic,
                definition.normal_scale,
                definition.alpha_cutoff,
                f32::from(sidedness as u8),
            ],
        }
    }

    fn vertex(
        &self,
        basis: Basis,
        source: MeshVertex,
        tangent: [f32; 4],
        coords: MaterialUvVertex,
    ) -> VisibilityMaterialVertex {
        let position = basis.linear * Vec3::from_array(source.position);
        let normal = (basis.normals * Vec3::from_array(source.normal)).normalize_or_zero();
        let [x, y, z, hand] = tangent;
        let tangent = (basis.linear * Vec3::new(x, y, z)).normalize_or_zero();
        let [mu, mv] = coords.metallic_roughness;
        let [nu, nv] = coords.normal;
        let [ou, ov] = coords.occlusion;
        let [eu, ev] = coords.emissive;
        VisibilityMaterialVertex {
            position: position.to_array(),
            color: std::array::from_fn(|channel| self.color[channel] * source.color[channel]),
            uv: source.uv,
            normal_roughness: normal.extend(self.roughness).to_array(),
            tangent: tangent.extend(hand * basis.handedness).to_array(),
            emissive_occlusion: self.emissive_occlusion,
            surface: self.surface,
            metal_normal_uv: [mu, mv, nu, nv],
            occlusion_emissive_uv: [ou, ov, eu, ev],
        }
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    min: Vec3,
    max: Vec3,
}

impl Bounds {
    fn empty() -> Self {
        Self {
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        }
    }

    fn include(&mut self, point: Vec3) {
        self.min = self.min.min(point);
        self.max = self.max.max(point);
    }

    fn include_instance(&mut self, center: Vec3, extent: Vec3) -> Result<()> {
        let min = center - extent;
        let max = center + extent;
        ensure!(
            min.is_finite() && max.is_finite(),
            "nonfinite authored indexed instance bounds"
        );
        self.include(min);
        self.include(max);
        Ok(())
    }
}

pub(crate) fn float_key(value: f32) -> u32 {
    if value == 0.0 { 0 } else { value.to_bits() }
}

pub(crate) fn basis_key(linear: Mat3) -> [u32; 9] {
    linear.to_cols_array().map(float_key)
}

fn reserve<T>(stream: &mut Vec<T>, additional: usize, limit: usize, label: &str) -> Result<()> {
    let required = stream.len().saturating_add(additional);
    ensure!(required <= limit, "{label} exceed the limit of {limit}");
    if required > stream.capacity() {
        let capacity = stream
            .capacity()
            .saturating_mul(2)
            .max(64)
            .max(required)
            .min(limit);
        stream.try_reserve_exact(capacity - stream.len())?;
    }
    Ok(())
}
