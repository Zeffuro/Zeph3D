use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize, Serializer};
use zeph_asset::AssetId;
use zeph_gameplay::GameplayValue;
use zeph_scene::{LocalTransform, VisualTransform};

use crate::{
    components::ComponentSet,
    prefab::{PrefabInstance, PrefabMember},
};

mod behavior;
pub(crate) mod bone_trigger;
mod editor_state;
mod script_targets;
mod transform;
mod world_selection;

pub use editor_state::EntityEditorState;
pub use world_selection::WorldSelectionSettings;

pub const MAX_SCENE_ENTITIES: usize = 10_000;
use zeph_gameplay::properties::{MAX_WORLD_COMPONENT, valid_world_transform};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityScene {
    pub entities: Vec<Entity>,
    #[serde(default)]
    pub prefab_instances: Vec<PrefabInstance>,
    #[serde(default)]
    pub character: Option<crate::CharacterSettings>,
    #[serde(default)]
    pub navigation: Option<Box<crate::NavigationSettings>>,
    #[serde(default)]
    pub duel: Option<Box<crate::DuelSettings>>,
    #[serde(default, deserialize_with = "crate::recipe::deserialize_unique_map")]
    pub particle_emitters: BTreeMap<String, crate::ParticleEmitterSettings>,
    #[serde(default, deserialize_with = "crate::recipe::deserialize_unique_map")]
    pub sensor_connections: BTreeMap<String, Vec<crate::TriggerConnection>>,
    #[serde(
        default,
        alias = "gameplay_integers",
        deserialize_with = "crate::recipe::deserialize_unique_map"
    )]
    pub gameplay_values: BTreeMap<String, GameplayValue>,
    #[serde(default)]
    pub script_visual_pointer_events: bool,
    #[serde(default)]
    pub world_selection: Option<WorldSelectionSettings>,
    #[serde(default)]
    pub terrain: Option<crate::TerrainSettings>,
    #[serde(default, deserialize_with = "crate::recipe::deserialize_unique_map")]
    pub(crate) editor_states: BTreeMap<String, EntityEditorState>,
    #[serde(skip)]
    pub(crate) prefab_members: BTreeMap<String, PrefabMember>,
    #[serde(skip)]
    pub(crate) resolved_prefab_anchors: BTreeSet<String>,
}

impl Serialize for EntityScene {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct AuthoredScene<'a> {
            entities: Vec<&'a Entity>,
            #[serde(skip_serializing_if = "<[PrefabInstance]>::is_empty")]
            prefab_instances: &'a [PrefabInstance],
            #[serde(skip_serializing_if = "Option::is_none")]
            character: &'a Option<crate::CharacterSettings>,
            #[serde(skip_serializing_if = "Option::is_none")]
            navigation: &'a Option<Box<crate::NavigationSettings>>,
            #[serde(skip_serializing_if = "Option::is_none")]
            duel: &'a Option<Box<crate::DuelSettings>>,
            #[serde(skip_serializing_if = "BTreeMap::is_empty")]
            particle_emitters: &'a BTreeMap<String, crate::ParticleEmitterSettings>,
            #[serde(skip_serializing_if = "BTreeMap::is_empty")]
            sensor_connections: &'a BTreeMap<String, Vec<crate::TriggerConnection>>,
            #[serde(skip_serializing_if = "BTreeMap::is_empty")]
            gameplay_values: &'a BTreeMap<String, GameplayValue>,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            script_visual_pointer_events: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            world_selection: &'a Option<WorldSelectionSettings>,
            #[serde(skip_serializing_if = "Option::is_none")]
            terrain: &'a Option<crate::TerrainSettings>,
            #[serde(skip_serializing_if = "BTreeMap::is_empty")]
            editor_states: &'a BTreeMap<String, EntityEditorState>,
        }

        self.ensure_prefab_members_synced()
            .map_err(serde::ser::Error::custom)?;
        AuthoredScene {
            entities: self
                .entities
                .iter()
                .filter(|entity| !self.prefab_members.contains_key(&entity.id))
                .collect(),
            prefab_instances: &self.prefab_instances,
            character: &self.character,
            navigation: &self.navigation,
            duel: &self.duel,
            particle_emitters: &self.particle_emitters,
            sensor_connections: &self.sensor_connections,
            gameplay_values: &self.gameplay_values,
            script_visual_pointer_events: self.script_visual_pointer_events,
            world_selection: &self.world_selection,
            terrain: &self.terrain,
            editor_states: &self.editor_states,
        }
        .serialize(serializer)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Entity {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default)]
    pub transform: EntityTransform,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<EntityVisual>,
    #[serde(default, skip_serializing_if = "ComponentSet::is_empty")]
    pub components: ComponentSet,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EntityVisual {
    Cube,
    Sprite {
        texture: AssetId,
        size: [f32; 2],
        #[serde(default, skip_serializing_if = "SpriteFacing::is_fixed")]
        facing: SpriteFacing,
    },
    Mesh {
        asset: AssetId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        material: Option<String>,
    },
    Skinned {
        asset: AssetId,
        #[serde(default)]
        playback: crate::AnimationPlayback,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        markers: Vec<crate::AnimationMarker>,
    },
}

impl EntityVisual {
    pub fn supports_visual_yaw(&self) -> bool {
        matches!(self, Self::Mesh { .. } | Self::Skinned { .. })
    }

    pub(crate) fn yaw_degrees(&self, entity: &Entity) -> f32 {
        if self.supports_visual_yaw() {
            entity.components.visual_yaw()
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpriteFacing {
    #[default]
    Fixed,
    FaceCamera,
    FaceCameraUpright,
}

impl SpriteFacing {
    pub(crate) fn is_fixed(&self) -> bool {
        *self == Self::Fixed
    }
}

impl Entity {
    pub(crate) fn sprite_texture(&self) -> Option<&AssetId> {
        match &self.visual {
            Some(EntityVisual::Sprite { texture, .. }) => Some(texture),
            _ => None,
        }
    }

    pub(crate) fn sprite_texture_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.sprite_texture().into_iter().chain(
            self.components
                .sprite_animation()
                .into_iter()
                .flat_map(crate::SpriteAnimation::image_textures),
        )
    }

    pub(crate) fn decal_textures(&self) -> impl Iterator<Item = (&AssetId, bool)> {
        self.components
            .projected_decal()
            .into_iter()
            .flat_map(|decal| decal.maps())
    }

    pub(crate) fn mesh_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.visual
            .as_ref()
            .into_iter()
            .chain(self.components.shared_visual_override())
            .filter_map(|visual| match visual {
                EntityVisual::Mesh { asset, .. } => Some(asset),
                _ => None,
            })
    }

    pub(crate) fn skin_id(&self) -> Option<&AssetId> {
        match &self.visual {
            Some(EntityVisual::Skinned { asset, .. }) => Some(asset),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct EntityTransform {
    pub translation: [f32; 3],
    pub rotation_degrees: [f32; 3],
    pub scale: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityWorldTransforms {
    pub world: Mat4,
    pub parent: Mat4,
}

impl Default for EntityTransform {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation_degrees: [0.0; 3],
            scale: [1.0; 3],
        }
    }
}

impl EntityTransform {
    pub(crate) fn local(self) -> LocalTransform {
        let [x, y, z] = self.rotation_degrees.map(f32::to_radians);
        LocalTransform {
            translation: Vec3::from_array(self.translation),
            rotation: Quat::from_euler(EulerRot::XYZ, x, y, z),
            scale: Vec3::from_array(self.scale),
        }
    }

    fn matrix(self) -> Result<Mat4> {
        ensure!(
            self.translation.iter().all(|value| value.is_finite())
                && self.rotation_degrees.iter().all(|value| value.is_finite())
                && self
                    .scale
                    .iter()
                    .all(|value| value.is_finite() && *value != 0.0),
            "transform requires finite values and nonzero scale"
        );
        let local = self.local();
        Ok(Mat4::from_scale_rotation_translation(
            local.scale,
            local.rotation,
            local.translation,
        ))
    }
}

impl EntityScene {
    pub fn new(entities: Vec<Entity>) -> Self {
        Self {
            entities,
            ..Self::default()
        }
    }

    pub fn world_transforms(&self, id: &str) -> Result<Option<EntityWorldTransforms>> {
        let Some(target) = self.entities.iter().position(|entity| entity.id == id) else {
            return Ok(None);
        };
        let (order, parents) = self.layout()?;
        let mut world = vec![Mat4::IDENTITY; self.entities.len()];
        for index in order {
            let parent = parents[index].map(|parent| world[parent]);
            let matrix = world_matrix(&self.entities[index], parent)?;
            if index == target {
                return Ok(Some(EntityWorldTransforms {
                    world: matrix,
                    parent: parent.unwrap_or(Mat4::IDENTITY),
                }));
            }
            world[index] = matrix;
        }
        Ok(None)
    }

    /// Scale affects inherited translation. Rigid orientation composes only authored rotations.
    pub fn world_rigid_transform(&self, id: &str) -> Result<Option<(Vec3, Quat)>> {
        let mut lookup = self.entity_lookup();
        let Some(entity) = lookup(id) else {
            return Ok(None);
        };
        let path = self.path_to_root(entity, lookup)?;
        let mut matrix = None;
        let mut rotation = Quat::IDENTITY;
        for entity in path.into_iter().rev() {
            matrix = Some(world_matrix(entity, matrix)?);
            rotation *= entity.transform.local().rotation;
        }
        Ok(Some((
            matrix.expect("at least one entity").w_axis.truncate(),
            rotation.normalize(),
        )))
    }

    pub(crate) fn path_to_root<'a>(
        &'a self,
        mut entity: &'a Entity,
        mut lookup: impl FnMut(&str) -> Option<&'a Entity>,
    ) -> Result<Vec<&'a Entity>> {
        let mut path = vec![entity];
        while let Some(parent) = entity.parent.as_deref() {
            ensure!(
                path.len() < self.entities.len(),
                "entity hierarchy contains a cycle"
            );
            entity = lookup(parent).with_context(|| format!("missing parent {parent:?}"))?;
            path.push(entity);
        }
        Ok(path)
    }

    pub(crate) fn visit_selected_visuals(
        &self,
        ids: &[String],
        mut visit: impl FnMut(&EntityVisual, Mat4) -> Result<()>,
    ) -> Result<()> {
        let selected: HashSet<_> = ids.iter().map(String::as_str).collect();
        self.visit_visual_transforms(
            |entity| selected.contains(entity.id.as_str()),
            |_, visual, world| visit(visual, world),
        )
    }

    pub(crate) fn visit_visual_transforms<'a>(
        &'a self,
        mut include: impl FnMut(&Entity) -> bool,
        mut visit: impl FnMut(&'a Entity, &'a EntityVisual, Mat4) -> Result<()>,
    ) -> Result<()> {
        let (order, parents) = self.layout()?;
        let mut world = vec![Mat4::IDENTITY; self.entities.len()];
        let mut included = vec![false; self.entities.len()];
        let mut visual_for = self.visual_resolver();
        for index in order {
            let entity = &self.entities[index];
            let parent = parents[index];
            world[index] = world_matrix(entity, parent.map(|parent| world[parent]))?;
            included[index] = include(entity) || parent.is_some_and(|parent| included[parent]);
            if included[index]
                && let Some(visual) = visual_for(entity)
            {
                let offset = Vec3::from_array(entity.components.visual_offset());
                let visual_world =
                    VisualTransform::local_matrix(offset, visual.yaw_degrees(entity))
                        .map_or(world[index], |local| world[index] * local);
                visit(entity, visual, visual_world)?;
            }
        }
        Ok(())
    }

    pub(crate) fn validate(&self) -> Result<()> {
        self.validate_structure()?;
        let mut lookup = self.entity_lookup();
        for entity in &self.entities {
            for reference in entity.components.entity_references() {
                let source = reference.target;
                ensure!(
                    reference.allows_self() || source != entity.id,
                    "entity {:?} cannot use itself as a {reference}",
                    entity.id
                );
                ensure!(
                    lookup(source).is_some(),
                    "missing {reference} {source:?} for entity {:?}",
                    entity.id
                );
            }
        }
        Ok(())
    }

    pub(crate) fn validate_structure(&self) -> Result<()> {
        zeph_scene::validate_gameplay_values(&self.gameplay_values)?;
        let (order, parents) = self.layout()?;
        self.validate_behavior_motion(&order, &parents)?;
        let mut world = vec![Mat4::IDENTITY; self.entities.len()];
        let mut luau_scripts = 0;
        let mut wasm_scripts = 0;
        for &index in &order {
            let entity = &self.entities[index];
            ensure!(
                valid_entity_name(&entity.name),
                "invalid name for entity {:?}",
                entity.id
            );
            entity
                .components
                .validate()
                .with_context(|| format!("components of entity {:?}", entity.id))?;
            entity.validate_animation_owner()?;
            if entity.components.bone_trigger_3d().is_some() {
                self.validate_bone_trigger_parent(index, parents[index])?;
            }
            if let Some((source, _)) = entity.components.active_luau() {
                luau_scripts += 1;
                ensure!(
                    luau_scripts <= zeph_scene::MAX_ENTITY_SCRIPTS,
                    "scene supports up to {} enabled Luau scripts",
                    zeph_scene::MAX_ENTITY_SCRIPTS
                );
                self.validate_script_owner(entity, "Luau Script", source)?;
            }
            if let Some(source) = entity.components.active_wasm() {
                wasm_scripts += 1;
                ensure!(
                    wasm_scripts <= zeph_scene::MAX_ENTITY_SCRIPTS,
                    "scene supports up to {} enabled Rust scripts",
                    zeph_scene::MAX_ENTITY_SCRIPTS
                );
                ensure!(
                    entity.components.active_luau().is_none(),
                    "entity {:?} cannot use Rust Script and Luau Script together",
                    entity.id
                );
                self.validate_script_owner(entity, "Rust Script", source)?;
            }
            if let Some(EntityVisual::Skinned {
                asset,
                playback,
                markers,
            }) = &entity.visual
            {
                ensure!(
                    asset.as_str().starts_with("anim/"),
                    "animation asset ID for entity {:?} must start with anim/",
                    entity.id
                );
                playback
                    .validate()
                    .with_context(|| format!("animation of entity {:?}", entity.id))?;
                crate::skinned::validate_marker_fields(markers)
                    .with_context(|| format!("animation markers of entity {:?}", entity.id))?;
            }
            if let Some(EntityVisual::Sprite { size, .. }) = &entity.visual {
                ensure!(
                    size.iter()
                        .all(|&value| value > 0.0 && value <= MAX_WORLD_COMPONENT),
                    "sprite size for entity {:?} must be finite, positive and at most {MAX_WORLD_COMPONENT}",
                    entity.id
                );
            }
            world[index] = world_matrix(entity, parents[index].map(|parent| world[parent]))?;
        }
        self.validate_spatial_motors(&order, &parents, &world)?;
        crate::physics_2d::validate_hierarchy(self, &order, &parents, &world)?;
        let mut lookup = self.entity_lookup();
        for (id, connections) in &self.sensor_connections {
            ensure!(
                lookup(id).is_some_and(|entity| entity.components.collider_2d().is_some()),
                "sensor connections for {id:?} require a 2D collider"
            );
            ensure!(
                !connections.is_empty()
                    && connections.len() <= crate::MAX_TRIGGER_CONNECTIONS
                    && connections.iter().all(|connection| matches!(
                        connection.event,
                        crate::CharacterTriggerPhase::Entered
                            | crate::CharacterTriggerPhase::Exited
                    )),
                "2D collider {id:?} needs 1 to {} Enter or Exit connections",
                crate::MAX_TRIGGER_CONNECTIONS
            );
        }
        if let Some(character) = &self.character {
            character.validate(self)?;
        }
        if let Some(navigation) = &self.navigation {
            navigation.validate(self)?;
        }
        if let Some(duel) = &self.duel {
            duel.validate(self)?;
        }
        self.validate_particle_emitters()?;
        self.validate_movement_trails()?;
        if let Some(terrain) = &self.terrain {
            terrain.validate()?;
        }
        Ok(())
    }

    pub(crate) fn has_game_components(&self) -> bool {
        self.entities
            .iter()
            .any(|entity| entity.components.game_components().next().is_some())
    }

    pub(crate) fn animation_machines(
        &self,
    ) -> impl Iterator<Item = (&str, &crate::AnimationStateMachine)> {
        self.entities.iter().filter_map(|entity| {
            Some((
                entity.id.as_str(),
                entity.components.animation_state_machine()?,
            ))
        })
    }

    pub fn animation_controller_applies(&self, entity: &str) -> bool {
        self.animation_controller_resolver()(entity).is_some()
    }

    pub fn animation_2d_controller_for(&self, id: &str) -> Option<&str> {
        self.animation_2d_controller_resolver()(id)
    }

    pub(crate) fn animation_2d_controller_resolver<'a>(
        &'a self,
    ) -> impl FnMut(&str) -> Option<&'a str> + 'a {
        let mut lookup = self.entity_lookup();
        move |id| {
            std::iter::successors(lookup(id), |entity| lookup(entity.parent.as_deref()?))
                .take(self.entities.len())
                .find(|entity| crate::physics_2d::movement_speed(entity).is_some())
                .map(|entity| entity.id.as_str())
        }
    }

    pub(crate) fn animation_controller_resolver<'a>(
        &'a self,
    ) -> impl FnMut(&str) -> Option<&'a str> + 'a {
        let mut lookup = self.entity_lookup();
        let player = self
            .character
            .as_ref()
            .map(|settings| settings.actor.as_str());
        move |id| {
            std::iter::successors(lookup(id), |entity| lookup(entity.parent.as_deref()?))
                .take(self.entities.len())
                .find(|entity| {
                    player == Some(entity.id.as_str())
                        || entity.components.character_motor_3d().is_some()
                })
                .map(|entity| entity.id.as_str())
        }
    }

    pub(crate) fn has_luau_scripts(&self) -> bool {
        self.entities
            .iter()
            .any(|entity| entity.components.active_luau().is_some())
    }

    pub(crate) fn has_wasm_scripts(&self) -> bool {
        self.entities
            .iter()
            .any(|entity| entity.components.active_wasm().is_some())
    }

    fn validate_script_owner(&self, entity: &Entity, label: &str, source: &AssetId) -> Result<()> {
        let id = &entity.id;
        let controlled = self.character.as_ref().is_some_and(|settings| {
            &settings.actor == id || settings.colliders.iter().any(|body| &body.entity == id)
        }) || self
            .navigation
            .as_ref()
            .is_some_and(|settings| settings.units.contains(id))
            || self
                .duel
                .as_ref()
                .is_some_and(|settings| settings.fighters.contains(id))
            || entity.components.game_components().next().is_some();
        ensure!(
            !controlled,
            "{label} on {id:?} ({source}) needs an entity without a gameplay or physics controller"
        );
        Ok(())
    }

    pub(crate) fn validate_runtime_components(&self) -> Result<()> {
        for entity in &self.entities {
            entity
                .components
                .validate_runtime()
                .with_context(|| format!("components of entity {:?}", entity.id))?;
        }
        self.validate_behavior_triggers()?;
        Ok(())
    }

    pub(crate) fn validate_reference_subset(&self, retained: &HashSet<&str>) -> Result<()> {
        for entity in &self.entities {
            if !retained.contains(entity.id.as_str()) {
                continue;
            }
            for reference in entity.components.entity_references() {
                let source = reference.target;
                ensure!(
                    retained.contains(source),
                    "Include {reference} {source:?} referenced by entity {:?}",
                    entity.id
                );
            }
        }
        Ok(())
    }

    pub(crate) fn ordered(&self) -> Result<Vec<usize>> {
        Ok(self.layout()?.0)
    }

    pub(crate) fn mesh_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.entities.iter().flat_map(Entity::mesh_ids)
    }

    pub(crate) fn skin_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.entities.iter().filter_map(Entity::skin_id)
    }

    pub(crate) fn sprite_texture_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.entities.iter().flat_map(Entity::sprite_texture_ids)
    }

    pub fn visual_resolver<'a>(&'a self) -> impl FnMut(&'a Entity) -> Option<&'a EntityVisual> {
        let mut lookup = self.entity_lookup();
        move |entity| {
            entity
                .components
                .shared_visual_override()
                .or_else(|| {
                    let source = entity.components.shared_visual_source()?;
                    lookup(source)?.visual.as_ref()
                })
                .or(entity.visual.as_ref())
        }
    }

    pub fn root_motion_avatar_candidates<'a>(
        &'a self,
        actor: &'a str,
    ) -> impl Iterator<Item = &'a Entity> {
        let mut visual_for = self.visual_resolver();
        self.entities.iter().filter(move |entity| {
            entity.parent.as_deref() == Some(actor) && visual_for(entity).is_none()
        })
    }

    fn entity_lookup<'a>(&'a self) -> impl FnMut(&str) -> Option<&'a Entity> {
        let mut lookup: Option<HashMap<_, _>> = None;
        move |id| {
            lookup
                .get_or_insert_with(|| {
                    self.entities
                        .iter()
                        .map(|entity| (entity.id.as_str(), entity))
                        .collect()
                })
                .get(id)
                .copied()
        }
    }

    pub fn character_branch<'a>(&'a self, root: &str) -> Result<impl Iterator<Item = &'a Entity>> {
        let (order, parents) = self.layout()?;
        let mut in_branch = vec![false; parents.len()];
        for index in order {
            in_branch[index] = self.entities[index].id == root
                || parents[index].is_some_and(|parent| in_branch[parent]);
        }
        Ok(self
            .entities
            .iter()
            .zip(in_branch)
            .filter_map(|(entity, included)| included.then_some(entity)))
    }

    pub(crate) fn layout(&self) -> Result<(Vec<usize>, Vec<Option<usize>>)> {
        let count = self.entities.len();
        ensure!(
            count <= MAX_SCENE_ENTITIES,
            "entity scene is limited to {MAX_SCENE_ENTITIES} entities"
        );
        let mut indices = HashMap::with_capacity(count);
        for (index, entity) in self.entities.iter().enumerate() {
            let id = entity.id.as_str();
            validate_entity_id(id)?;
            ensure!(
                indices.insert(id, index).is_none(),
                "duplicate entity ID {id:?}"
            );
        }
        let mut first_child = vec![None; count];
        let mut next_sibling = vec![None; count];
        let mut parents = vec![None; count];
        for (index, entity) in self.entities.iter().enumerate().rev() {
            if let Some(parent) = entity.parent.as_deref() {
                let parent = *indices.get(parent).with_context(|| {
                    format!("missing parent {parent:?} for entity {:?}", entity.id)
                })?;
                parents[index] = Some(parent);
                next_sibling[index] = first_child[parent].replace(index);
            }
        }
        let mut ordered = Vec::with_capacity(count);
        ordered.extend(
            parents
                .iter()
                .enumerate()
                .filter_map(|(index, parent)| parent.is_none().then_some(index)),
        );
        let mut head = 0;
        while let Some(&index) = ordered.get(head) {
            let mut child = first_child[index];
            while let Some(index) = child {
                ordered.push(index);
                child = next_sibling[index];
            }
            head += 1;
        }
        ensure!(ordered.len() == count, "entity hierarchy contains a cycle");
        Ok((ordered, parents))
    }
}

pub(crate) const MAX_ENTITY_NAME_CHARS: usize = 120;

pub(crate) fn valid_entity_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.chars().count() <= MAX_ENTITY_NAME_CHARS
        && !name.chars().any(char::is_control)
}

pub(crate) fn validate_entity_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')),
        "invalid entity ID {id:?}"
    );
    Ok(())
}

pub(crate) fn world_matrix(entity: &Entity, parent: Option<Mat4>) -> Result<Mat4> {
    let local = entity
        .transform
        .matrix()
        .with_context(|| format!("entity {:?}", entity.id))?;
    let matrix = parent.map_or(local, |parent| parent * local);
    ensure!(
        valid_world_transform(matrix),
        "entity {:?} has an out-of-range or singular world transform",
        entity.id
    );
    Ok(matrix)
}
