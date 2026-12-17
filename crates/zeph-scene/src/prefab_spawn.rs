use std::{collections::HashMap, ops::Range, sync::Arc};

use anyhow::{Context, Result, ensure};
use glam::{Mat3, Mat4, Vec3};
use zeph_ecs::World;
use zeph_gameplay::{
    OutlineStyle,
    properties::{MAX_WORLD_COMPONENT, valid_world_transform},
    runtime_entities::{RuntimeEntity, SpawnError},
};
use zeph_schedule::Resources;

use crate::{EntityId, Extraction, LocalTransform, Pose, Runtime, Visual, VisualTransform};
use crate::{
    raycasts::RuntimeEntityState,
    script_state::{ScriptOutlines, ScriptState},
};

mod components;
mod inspection;
#[cfg(feature = "luau")]
mod luau_burst;
mod scripts;
#[cfg(feature = "luau")]
use luau_burst::PreparedLuau;
#[cfg(feature = "luau")]
pub(crate) use luau_burst::prepare_luau_workers;
#[cfg(not(feature = "luau"))]
struct PreparedLuau;
pub use components::SpawnedComponent;
use scripts::ScriptLists;
pub use scripts::{ScriptMember, ScriptRecipe, ScriptRecipes};
pub(crate) use scripts::{ScriptNames, ScriptOwners};

#[cfg(test)]
mod tests;

pub struct PrefabSpawnNode {
    pub parent: Option<usize>,
    pub local: LocalTransform,
    pub visual: Option<Visual>,
    pub visual_transform: VisualTransform,
    pub visible: bool,
}

impl PrefabSpawnNode {
    pub fn rest_world_transforms(nodes: &[Self]) -> Result<Vec<Mat4>> {
        ensure!(
            nodes.first().is_some_and(|node| node.parent.is_none()),
            "spawn prefab needs a root"
        );
        let mut world = Vec::<Mat4>::with_capacity(nodes.len());
        for (index, node) in nodes.iter().enumerate() {
            let local = node.local;
            ensure!(local.rotation.is_normalized(), "invalid prefab node");
            let transform = Mat4::from_scale_rotation_translation(
                local.scale,
                local.rotation,
                if index == 0 {
                    Vec3::ZERO
                } else {
                    local.translation
                },
            );
            let matrix = if index == 0 {
                transform
            } else {
                *node
                    .parent
                    .and_then(|parent| world.get(parent))
                    .context("spawn prefab parents must precede their children")?
                    * transform
            };
            ensure!(
                valid_world_transform(matrix),
                "invalid prefab world transform"
            );
            world.push(matrix);
        }
        Ok(world)
    }
}

#[derive(Clone, Copy, Default)]
pub struct PrefabDrawBudget {
    pub streamed_vertices: usize,
    pub expanded_indices: usize,
    pub blend_pairs: usize,
    pub movement_trail_segments: usize,
    pub packed: PrefabPackedBudget,
}

impl From<usize> for PrefabDrawBudget {
    fn from(streamed_vertices: usize) -> Self {
        Self {
            streamed_vertices,
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct PrefabPackedBudget {
    pub vertices: usize,
    pub indices: usize,
    pub draws: usize,
    pub groups: usize,
}

impl PrefabPackedBudget {
    fn within(self, limit: Self) -> bool {
        self.vertices <= limit.vertices
            && self.indices <= limit.indices
            && self.draws <= limit.draws
            && self.groups <= limit.groups
    }

    fn add(self, cost: Self) -> Self {
        Self {
            vertices: self.vertices.saturating_add(cost.vertices),
            indices: self.indices.saturating_add(cost.indices),
            draws: self.draws.saturating_add(cost.draws),
            groups: self.groups.saturating_add(cost.groups),
        }
    }

    fn release(&mut self, cost: Self) {
        self.vertices -= cost.vertices;
        self.indices -= cost.indices;
        self.draws -= cost.draws;
        self.groups -= cost.groups;
    }
}

#[derive(Default)]
pub struct SpawnedAttachments {
    pub components: Vec<SpawnedComponent>,
    pub outlines: Vec<(usize, OutlineStyle)>,
}

pub enum PrefabSpawnEvent {
    Spawned {
        recipe: usize,
        tick: u64,
        position: Vec3,
        entities: Box<[EntityId]>,
    },
    Retired {
        entities: Box<[EntityId]>,
    },
}

#[derive(Clone, Copy, Default)]
struct Cost {
    nodes: usize,
    draw: PrefabDrawBudget,
    scripts: [usize; 2],
}

impl Cost {
    fn within(self, limit: Self) -> bool {
        self.nodes <= limit.nodes
            && self.draw.streamed_vertices <= limit.draw.streamed_vertices
            && self.draw.expanded_indices <= limit.draw.expanded_indices
            && self.draw.blend_pairs <= limit.draw.blend_pairs
            && self.draw.movement_trail_segments <= limit.draw.movement_trail_segments
            && self.draw.packed.within(limit.draw.packed)
            && self.scripts[0] <= limit.scripts[0]
            && self.scripts[1] <= limit.scripts[1]
    }

    fn add(self, cost: Self) -> Self {
        Self {
            nodes: self.nodes.saturating_add(cost.nodes),
            draw: PrefabDrawBudget {
                streamed_vertices: self
                    .draw
                    .streamed_vertices
                    .saturating_add(cost.draw.streamed_vertices),
                expanded_indices: self
                    .draw
                    .expanded_indices
                    .saturating_add(cost.draw.expanded_indices),
                blend_pairs: self.draw.blend_pairs.saturating_add(cost.draw.blend_pairs),
                movement_trail_segments: self
                    .draw
                    .movement_trail_segments
                    .saturating_add(cost.draw.movement_trail_segments),
                packed: self.draw.packed.add(cost.draw.packed),
            },
            scripts: [
                self.scripts[0].saturating_add(cost.scripts[0]),
                self.scripts[1].saturating_add(cost.scripts[1]),
            ],
        }
    }

    fn release(&mut self, cost: Self) {
        self.nodes -= cost.nodes;
        self.draw.streamed_vertices -= cost.draw.streamed_vertices;
        self.draw.expanded_indices -= cost.draw.expanded_indices;
        self.draw.blend_pairs -= cost.draw.blend_pairs;
        self.draw.movement_trail_segments -= cost.draw.movement_trail_segments;
        self.draw.packed.release(cost.draw.packed);
        self.scripts[0] -= cost.scripts[0];
        self.scripts[1] -= cost.scripts[1];
    }
}

struct Template {
    key: String,
    nodes: Vec<PrefabSpawnNode>,
    member_names: Vec<String>,
    cost: Cost,
    min: Vec3,
    max: Vec3,
    recipe: Option<usize>,
    scripts: ScriptRecipes,
    components: Vec<SpawnedComponent>,
    outlines: Vec<(usize, OutlineStyle)>,
    indexed_rest: Vec<Option<Arc<(Visual, Mat3)>>>,
}

impl Template {
    fn new(
        key: &str,
        nodes: Vec<PrefabSpawnNode>,
        draw: PrefabDrawBudget,
        recipe: Option<usize>,
        scripts: ScriptRecipes,
        mut attachments: SpawnedAttachments,
    ) -> Result<Self> {
        let mut min = Vec3::ZERO;
        let mut max = Vec3::ZERO;
        let world = PrefabSpawnNode::rest_world_transforms(&nodes)?;
        for &matrix in &world {
            let point = matrix.w_axis.truncate();
            min = min.min(point);
            max = max.max(point);
        }
        let indexed_rest = if draw.expanded_indices == 0 {
            Vec::new()
        } else {
            nodes
                .iter()
                .zip(world)
                .map(|(node, world)| {
                    let visual = node.visual.filter(|visual| {
                        matches!(
                            visual,
                            Visual::Cube | Visual::Mesh(_) | Visual::MaterialMesh { .. }
                        )
                    })?;
                    let world_visual = node.visual_transform.apply(world);
                    let point = world_visual.w_axis.truncate();
                    min = min.min(point);
                    max = max.max(point);
                    Some(Arc::new((visual, Mat3::from_mat4(world_visual))))
                })
                .collect()
        };
        scripts.validate(nodes.len())?;
        for component in &attachments.components {
            component.validate(nodes.len())?;
        }
        attachments
            .outlines
            .sort_unstable_by_key(|&(member, _)| member);
        ensure!(
            attachments.outlines.iter().all(|&(member, style)| {
                nodes.get(member).is_some_and(|node| node.visual.is_some()) && style.is_valid()
            }) && attachments
                .outlines
                .windows(2)
                .all(|pair| pair[0].0 != pair[1].0),
            "invalid or repeated prefab outline member"
        );
        Ok(Self {
            key: key.to_owned(),
            member_names: Vec::new(),
            cost: Cost {
                nodes: nodes.len(),
                draw,
                scripts: scripts.count(),
            },
            nodes,
            min,
            max,
            recipe,
            scripts,
            components: attachments.components,
            outlines: attachments.outlines,
            indexed_rest,
        })
    }

    fn accepts(&self, position: Vec3) -> bool {
        position.is_finite()
            && (position + self.min)
                .cmpge(Vec3::splat(-MAX_WORLD_COMPONENT))
                .all()
            && (position + self.max)
                .cmple(Vec3::splat(MAX_WORLD_COMPONENT))
                .all()
    }
}

enum Request {
    Spawn {
        owner: EntityId,
        template: usize,
        token: RuntimeEntity,
        position: Vec3,
    },
    Despawn(RuntimeEntity),
}

struct Instance {
    owner: EntityId,
    root: EntityId,
    number: u64,
    template: usize,
    cost: Cost,
    retiring: bool,
    observed: bool,
}

#[derive(Default)]
pub(crate) struct SpawnState {
    keys: HashMap<String, usize>,
    templates: Vec<Template>,
    grants: HashMap<EntityId, Vec<usize>>,
    requests: Vec<Request>,
    live: HashMap<RuntimeEntity, Instance>,
    owned: HashMap<EntityId, Vec<RuntimeEntity>>,
    limit: Cost,
    reserved: Cost,
    events: Vec<PrefabSpawnEvent>,
    hierarchy_revision: u64,
    spawned_count: u64,
}

impl SpawnState {
    pub(crate) fn reserve_authored_script(&mut self, language: usize) {
        self.reserved.scripts[language] += 1;
    }

    pub(crate) fn events(&self, range: Range<usize>) -> &[PrefabSpawnEvent] {
        &self.events[range]
    }

    pub(crate) fn enabled_for(&self, owner: EntityId) -> bool {
        self.grants.contains_key(&owner)
    }

    pub(super) fn scripted_members(&self) -> impl Iterator<Item = &ScriptMember> {
        self.templates
            .iter()
            .filter(|_| !self.grants.is_empty())
            .flat_map(|template| &template.scripts.members)
    }

    pub(crate) fn checkpoint(&self) -> usize {
        self.requests.len()
    }

    pub(crate) fn rollback(&mut self, checkpoint: usize) {
        for request in self.requests.drain(checkpoint..) {
            match request {
                Request::Spawn { template, .. } => {
                    self.reserved.release(self.templates[template].cost)
                }
                Request::Despawn(token) => {
                    self.live.get_mut(&token).expect("staged prefab").retiring = false
                }
            }
        }
    }

    pub(crate) fn spawn(
        &mut self,
        owner: EntityId,
        key: &str,
        position: Vec3,
    ) -> Result<RuntimeEntity, SpawnError> {
        let grants = self.grants.get(&owner).ok_or(SpawnError::Unavailable)?;
        let template = self
            .keys
            .get(key)
            .copied()
            .filter(|id| grants.contains(id))
            .ok_or(SpawnError::UnknownPrefab)?;
        let prefab = &self.templates[template];
        if !prefab.accepts(position) {
            return Err(SpawnError::InvalidPosition);
        }
        let reserved = self.reserved.add(prefab.cost);
        if !reserved.within(self.limit) {
            return Err(SpawnError::Capacity);
        }
        let token = crate::raycasts::allocate_runtime_entity().ok_or(SpawnError::Capacity)?;
        self.requests.push(Request::Spawn {
            owner,
            template,
            token,
            position,
        });
        self.reserved = reserved;
        Ok(token)
    }

    pub(crate) fn despawn(&mut self, owner: EntityId, token: RuntimeEntity) -> bool {
        let Some(instance) = self
            .live
            .get_mut(&token)
            .filter(|instance| instance.owner == owner && !instance.retiring)
        else {
            return false;
        };
        instance.retiring = true;
        self.requests.push(Request::Despawn(token));
        true
    }

    fn apply(&mut self, commit: &mut FixedCommit<'_, '_>, tick: u64) -> Result<()> {
        let mut requests = std::mem::take(&mut self.requests);
        #[cfg(feature = "luau")]
        let mut prepared = PreparedLuau::prepare(&self.templates, &requests);
        #[cfg(not(feature = "luau"))]
        let mut prepared = PreparedLuau;
        let mut failure = None;
        for (request_index, request) in requests.drain(..).enumerate() {
            match request {
                Request::Spawn {
                    owner,
                    template: template_index,
                    token,
                    position,
                } => {
                    let template = &self.templates[template_index];
                    if commit.world.get::<Pose>(owner).is_err() {
                        self.reserved.release(template.cost);
                        continue;
                    }
                    let first = commit.extraction.nodes.len();
                    for (index, node) in template.nodes.iter().enumerate() {
                        let mut local = node.local;
                        if index == 0 {
                            local.translation = position;
                        }
                        let entity = commit.world.spawn((Pose {
                            node_index: first + index,
                            previous: local,
                            current: local,
                            offset: local.rotation,
                            has_spin: false,
                        },));
                        commit.extraction.push_node(
                            entity,
                            node.parent.map(|parent| first + parent),
                            node.visual,
                            node.visual_transform.clone(),
                            node.visible,
                            true,
                        );
                        if let Some(Some(rest)) = template.indexed_rest.get(index) {
                            commit.extraction.nodes[first + index].indexed_prefab_rest =
                                Some(Arc::clone(rest));
                        }
                    }
                    let root = commit.extraction.nodes[first].entity;
                    let instance = Instance {
                        owner,
                        root,
                        number: self.spawned_count + 1,
                        template: template_index,
                        cost: template.cost,
                        retiring: false,
                        observed: template.recipe.is_some(),
                    };
                    let node_ids = || {
                        commit.extraction.nodes[first..]
                            .iter()
                            .map(|node| node.entity)
                            .collect::<Box<[_]>>()
                    };
                    let nodes =
                        (instance.observed || !template.scripts.members.is_empty()).then(node_ids);
                    let staged = template
                        .components
                        .iter()
                        .try_for_each(|component| {
                            component.attach(commit.world, |node| {
                                commit.extraction.nodes[first + node].entity
                            })
                        })
                        .and_then(|()| {
                            if template.scripts.members.is_empty() {
                                return Ok(Vec::new());
                            }
                            let nodes = nodes.as_deref().expect("scripted instance nodes");
                            commit.guests.stage(
                                &template.scripts,
                                nodes,
                                &self.keys,
                                (!template.components.is_empty()).then_some((
                                    commit.owners.native.groups.as_ref(),
                                    &*commit.world,
                                )),
                                (&mut prepared, request_index),
                            )
                        });
                    match staged {
                        Ok(scripts) => {
                            for mut script in scripts {
                                if !script.prefabs.is_empty() {
                                    self.grants
                                        .insert(script.entity, std::mem::take(&mut script.prefabs));
                                }
                                commit.guests.install(script, commit.owners);
                            }
                        }
                        Err(error) => {
                            self.reserved.release(instance.cost);
                            retire_instance(
                                commit.world,
                                commit.extraction,
                                commit.entities,
                                instance,
                            );
                            failure.get_or_insert(error);
                            continue;
                        }
                    }
                    for &(member, style) in &template.outlines {
                        commit
                            .outlines
                            .bind(commit.extraction.nodes[first + member].entity, style);
                    }
                    for &index in &template.scripts.transform_writable {
                        commit.extraction.nodes[first + index].runtime_transform_writable = true;
                    }
                    if let Some(recipe) = template.recipe {
                        self.events.push(PrefabSpawnEvent::Spawned {
                            recipe,
                            tick,
                            position,
                            entities: nodes.expect("observed instance nodes"),
                        });
                    }
                    if commit.owners.names.contains(owner) {
                        self.owned.entry(owner).or_default().push(token);
                    }
                    commit.entities.bind_handle(owner, root, token);
                    self.spawned_count = instance.number;
                    self.live.insert(token, instance);
                    self.hierarchy_revision += 1;
                }
                Request::Despawn(token) => {
                    self.retire(commit, token, true);
                }
            }
        }
        self.requests = requests;
        failure.map_or(Ok(()), Err)
    }

    fn retire(
        &mut self,
        commit: &mut FixedCommit<'_, '_>,
        root: RuntimeEntity,
        publish_root: bool,
    ) {
        let mut owned = Vec::new();
        self.retire_one(commit, root, publish_root, &mut owned);
        while let Some(child) = owned.pop() {
            self.retire_one(commit, child, true, &mut owned);
        }
    }

    fn retire_one(
        &mut self,
        commit: &mut FixedCommit<'_, '_>,
        token: RuntimeEntity,
        publish: bool,
        owned: &mut Vec<RuntimeEntity>,
    ) {
        let Some(instance) = self.live.remove(&token) else {
            return;
        };
        self.hierarchy_revision += 1;
        if let Some(siblings) = self.owned.get_mut(&instance.owner) {
            siblings.retain(|child| *child != token);
        }
        let first = commit.extraction.indices[&instance.root];
        let nodes = &commit.extraction.nodes[first..first + instance.cost.nodes];
        let template = &self.templates[instance.template];
        commit.outlines.retire(
            template
                .outlines
                .iter()
                .map(|&(member, _)| nodes[member].entity),
        );
        if instance.cost.scripts != [0, 0] {
            for node in nodes {
                self.grants.remove(&node.entity);
                if let Some(children) = self.owned.remove(&node.entity) {
                    owned.extend(children);
                }
                commit.guests.retire(node.entity, commit.owners);
            }
        }
        if instance.observed && publish {
            self.events.push(PrefabSpawnEvent::Retired {
                entities: nodes.iter().map(|node| node.entity).collect(),
            });
        }
        self.reserved.release(instance.cost);
        retire_instance(commit.world, commit.extraction, commit.entities, instance);
    }
}

struct FixedCommit<'state, 'owners> {
    world: &'state mut World,
    extraction: &'state mut Extraction,
    entities: &'state mut RuntimeEntityState,
    outlines: &'state mut ScriptOutlines,
    guests: ScriptLists<'state>,
    owners: &'state mut ScriptOwners<'owners>,
}

fn retire_instance(
    world: &mut World,
    extraction: &mut Extraction,
    entities: &mut RuntimeEntityState,
    instance: Instance,
) {
    let first = extraction.indices[&instance.root];
    let end = first + instance.cost.nodes;
    extraction.root_keys.clear();
    extraction.root_order_mismatch = false;
    for node in extraction.nodes.drain(first..end) {
        extraction.indices.remove(&node.entity);
        entities.retire_handles(node.entity);
        world
            .despawn(node.entity)
            .expect("spawned prefab node is live");
    }
    for (index, node) in extraction.nodes.iter_mut().enumerate().skip(first) {
        extraction.indices.insert(node.entity, index);
        world
            .get_mut::<Pose>(node.entity)
            .expect("surviving scene node has a pose")
            .node_index = index;
        node.parent = node.parent.map(|parent| {
            if parent >= end {
                parent - instance.cost.nodes
            } else {
                parent
            }
        });
    }
}

pub(crate) fn commit(
    world: &mut World,
    resources: &mut Resources,
    owners: &mut ScriptOwners<'_>,
    tick: u64,
) -> (Option<Range<usize>>, Result<()>) {
    if resources
        .get::<ScriptState>()
        .is_none_or(|state| state.prefab_spawns.requests.is_empty())
    {
        return (None, Ok(()));
    }
    resources
        .with_pair_mut(|state: &mut ScriptState, extraction: &mut Extraction| {
            let (guests, spawns, entities, outlines) = ScriptLists::from_state(state);
            let first = spawns.events.len();
            let result = spawns.apply(
                &mut FixedCommit {
                    world,
                    extraction,
                    entities,
                    guests,
                    owners,
                    outlines,
                },
                tick,
            );
            (Some(first..spawns.events.len()), result)
        })
        .expect("prefab spawn resources")
}

impl Runtime {
    pub fn set_prefab_spawn_capacity(&mut self, nodes: usize, draw: impl Into<PrefabDrawBudget>) {
        self.ensure_script_state();
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .expect("script state");
        state.prefab_spawns.limit = Cost {
            nodes,
            draw: draw.into(),
            scripts: [crate::MAX_ENTITY_SCRIPTS; 2],
        };
    }

    pub fn set_prefab_packed_capacity(&mut self, capacity: PrefabPackedBudget) {
        if let Some(mut state) = self.resources.get_mut::<ScriptState>() {
            state.prefab_spawns.limit.draw.packed = capacity;
        }
    }

    pub fn register_spawn_prefab(
        &mut self,
        key: &str,
        nodes: Vec<PrefabSpawnNode>,
        vertices: usize,
    ) -> Result<()> {
        self.register_scripted_spawn_prefab(key, nodes, vertices, None, ScriptRecipes::default())
    }

    /// Observe committed changes in an external owner that uses these entities.
    pub fn register_observed_spawn_prefab(
        &mut self,
        key: &str,
        nodes: Vec<PrefabSpawnNode>,
        vertices: usize,
        recipe: usize,
    ) -> Result<()> {
        self.register_scripted_spawn_prefab(
            key,
            nodes,
            vertices,
            Some(recipe),
            ScriptRecipes::default(),
        )
    }

    pub fn register_scripted_spawn_prefab(
        &mut self,
        key: &str,
        nodes: Vec<PrefabSpawnNode>,
        vertices: usize,
        recipe: Option<usize>,
        scripts: ScriptRecipes,
    ) -> Result<()> {
        self.register_spawn_prefab_with_components(
            key,
            nodes,
            vertices,
            recipe,
            scripts,
            Vec::new(),
        )
    }

    pub fn register_spawn_prefab_with_components(
        &mut self,
        key: &str,
        nodes: Vec<PrefabSpawnNode>,
        vertices: usize,
        recipe: Option<usize>,
        scripts: ScriptRecipes,
        components: Vec<SpawnedComponent>,
    ) -> Result<()> {
        self.register_spawn_prefab_with_attachments(
            key,
            nodes,
            vertices,
            recipe,
            scripts,
            SpawnedAttachments {
                components,
                ..Default::default()
            },
        )
    }

    pub fn register_spawn_prefab_with_attachments(
        &mut self,
        key: &str,
        nodes: Vec<PrefabSpawnNode>,
        draw: impl Into<PrefabDrawBudget>,
        recipe: Option<usize>,
        scripts: ScriptRecipes,
        attachments: SpawnedAttachments,
    ) -> Result<()> {
        let template = Template::new(key, nodes, draw.into(), recipe, scripts, attachments)?;
        template.scripts.prepare(self)?;
        self.ensure_script_state();
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .expect("script state");
        let spawns = &mut state.prefab_spawns;
        ensure!(
            !spawns.keys.contains_key(key),
            "duplicate spawn prefab {key:?}"
        );
        spawns.keys.insert(key.to_owned(), spawns.templates.len());
        spawns.templates.push(template);
        Ok(())
    }

    pub fn take_prefab_spawn_events(&mut self) -> Vec<PrefabSpawnEvent> {
        self.resources
            .get_mut::<ScriptState>()
            .map(|mut state| std::mem::take(&mut state.prefab_spawns.events))
            .unwrap_or_default()
    }

    /// Roll back a failed external enrollment if the instance has not already retired.
    pub fn reject_observed_prefab(&mut self, root: EntityId) -> Result<()> {
        let world = &mut self.world;
        let mut owners = ScriptOwners {
            native: &self.native_properties,
            names: &mut self.spawned_script_names,
            #[cfg(feature = "luau")]
            luau: &mut self.entity_luau,
            #[cfg(feature = "wasm")]
            wasm: &mut self.entity_wasm,
        };
        let retirements = self
            .resources
            .with_pair_mut(|state: &mut ScriptState, extraction: &mut Extraction| {
                if !extraction.indices.contains_key(&root) {
                    return Ok(None);
                }
                let (guests, spawns, entities, outlines) = ScriptLists::from_state(state);
                let token = spawns.live.iter().find_map(|(&token, instance)| {
                    (instance.observed && instance.root == root).then_some(token)
                });
                let token = token.context("missing observed prefab for rollback")?;
                let first = spawns.events.len();
                spawns.retire(
                    &mut FixedCommit {
                        world,
                        extraction,
                        guests,
                        entities,
                        outlines,
                        owners: &mut owners,
                    },
                    token,
                    false,
                );
                Ok::<_, anyhow::Error>(Some(first..spawns.events.len()))
            })
            .expect("prefab spawn resources")?;
        if let Some(retirements) = retirements {
            self.property_topology.node_added();
            if !retirements.is_empty()
                && let Some(observe) = &self.prefab_commit_observer
            {
                observe(&mut self.resources, retirements);
            }
        }
        Ok(())
    }

    pub fn enable_prefab_spawn_for<'a>(
        &mut self,
        owner: EntityId,
        keys: impl IntoIterator<Item = &'a str>,
    ) -> Result<()> {
        self.world.get::<Pose>(owner)?;
        self.ensure_script_state();
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .expect("script state");
        let spawns = &mut state.prefab_spawns;
        let keys = keys
            .into_iter()
            .map(|key| {
                spawns
                    .keys
                    .get(key)
                    .copied()
                    .with_context(|| format!("unknown spawn prefab {key:?}"))
            })
            .collect::<Result<Vec<_>>>()?;
        if !keys.is_empty() {
            spawns.grants.insert(owner, keys);
            self.prefab_spawn_enabled = true;
            self.property_topology.enable();
        }
        Ok(())
    }
}
