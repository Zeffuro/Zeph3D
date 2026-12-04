use anyhow::{Context, Result, ensure};
use glam::{Mat3, Mat4, Vec3};
use std::{collections::HashMap, sync::Arc};
use zeph_gameplay::{
    OutlineStyle,
    properties::{EntityProperties, valid_world_transform},
};
use zeph_schedule::{ComponentAccess, Resources};

use crate::{
    EntityId, Extraction, LocalTransform, Pose, Runtime, Visual, VisualTransform,
    script_state::ScriptState,
};

type PrefabVisualRest = (Visual, Mat3);
pub(super) type VisualTransformConstraint =
    Arc<dyn Fn(EntityId, Option<&PrefabVisualRest>, Mat4) -> Result<()> + Send + Sync>;

impl Pose {
    pub(crate) fn begin_script_property_tick(&mut self) {
        self.previous.translation = self.current.translation;
        self.previous.scale = self.current.scale;
        if !self.has_spin {
            self.previous.rotation = self.current.rotation;
        }
    }

    pub(crate) fn script_properties(&self, outline: Option<OutlineStyle>) -> EntityProperties {
        EntityProperties {
            translation: self.current.translation.to_array(),
            rotation: self.current.rotation,
            scale: self.current.scale.to_array(),
            rotation_driven: self.has_spin,
            outline,
        }
    }
}

impl LocalTransform {
    pub(crate) fn from_script_properties(properties: EntityProperties) -> Self {
        Self {
            translation: Vec3::from_array(properties.translation),
            rotation: properties.rotation,
            scale: Vec3::from_array(properties.scale),
        }
    }

    pub(crate) fn copy_into_script_properties(self, properties: &mut EntityProperties) {
        properties.translation = self.translation.to_array();
        properties.rotation = self.rotation;
        properties.scale = self.scale.to_array();
    }
}

#[derive(Default, PartialEq)]
pub(super) enum TopologyState {
    #[default]
    Unused,
    Dirty,
    Ready,
}

impl TopologyState {
    pub fn enable(&mut self) {
        if *self == Self::Unused {
            *self = Self::Dirty;
        }
    }

    pub fn node_added(&mut self) {
        if *self == Self::Ready {
            *self = Self::Dirty;
        }
    }

    pub fn refresh(&mut self, resources: &mut Resources) {
        if *self != Self::Dirty {
            return;
        }
        let hierarchy = TransformHierarchy::from_scene(
            &resources.get::<Extraction>().expect("scene extraction"),
        );
        resources
            .get_mut::<ScriptState>()
            .expect("registered property script")
            .hierarchy = hierarchy;
        *self = Self::Ready;
    }
}

impl Runtime {
    /// Validate a visual's candidate world transform before a script edit commits.
    pub fn constrain_script_visual_transforms(
        &mut self,
        check: impl Fn(EntityId, Option<&PrefabVisualRest>, Mat4) -> Result<()> + Send + Sync + 'static,
    ) {
        self.resources
            .get_mut::<Extraction>()
            .expect("extraction resource")
            .script_visual_constraint = Some(Arc::new(check));
        self.property_topology.node_added();
    }

    /// Permit scripts to edit this branch through a discovered entity handle.
    /// The caller must ensure that simulation and rendering support motion on this branch.
    pub fn allow_runtime_transform_writes(&mut self, entity: EntityId) -> Result<()> {
        self.world.get::<Pose>(entity)?;
        let mut scene = self
            .resources
            .get_mut::<Extraction>()
            .expect("scene extraction");
        let index = *scene
            .indices
            .get(&entity)
            .context("entity is outside this scene")?;
        if !scene.nodes[index].runtime_transform_writable {
            scene.nodes[index].runtime_transform_writable = true;
            self.property_topology.node_added();
        }
        Ok(())
    }

    pub(super) fn refresh_property_hierarchy(&mut self) {
        if self.property_topology == TopologyState::Unused
            && crate::raycasts::has_source()
            && self.resources.get::<ScriptState>().is_some()
        {
            self.property_topology.enable();
        }
        self.property_topology.refresh(&mut self.resources);
    }
}

struct Link {
    entity: EntityId,
    runtime_transform_writable: bool,
    parent: Option<usize>,
    first_child: Option<usize>,
    next_sibling: Option<usize>,
    local_visual: VisualTransform,
    indexed_prefab_rest: Option<Arc<PrefabVisualRest>>,
}

#[derive(Default)]
pub(super) struct TransformHierarchy {
    indices: HashMap<EntityId, usize>,
    links: Vec<Link>,
    ancestors: Vec<usize>,
    pending: Vec<(usize, Mat4)>,
    replacements: HashMap<EntityId, LocalTransform>,
    visual_constraint: Option<VisualTransformConstraint>,
}

impl TransformHierarchy {
    fn from_scene(scene: &Extraction) -> Self {
        let mut links: Vec<Link> = Vec::with_capacity(scene.nodes.len());
        for node in &scene.nodes {
            links.push(Link {
                entity: node.entity,
                runtime_transform_writable: node.runtime_transform_writable,
                parent: node.parent,
                first_child: None,
                next_sibling: None,
                local_visual: node.local_visual.clone(),
                indexed_prefab_rest: node.indexed_prefab_rest.clone(),
            });
        }
        for index in (0..links.len()).rev() {
            if let Some(parent) = links[index].parent {
                links[index].next_sibling = links[parent].first_child.replace(index);
            }
        }
        Self {
            indices: scene.indices.clone(),
            links,
            visual_constraint: scene.script_visual_constraint.clone(),
            ..Self::default()
        }
    }

    pub fn child(&self, entity: EntityId, index: usize) -> Option<EntityId> {
        let mut child = self.links[*self.indices.get(&entity)?].first_child?;
        for _ in 0..index {
            child = self.links[child].next_sibling?;
        }
        Some(self.links[child].entity)
    }

    pub fn runtime_transform_writable(&self, entity: EntityId) -> bool {
        self.indices
            .get(&entity)
            .is_some_and(|&index| self.links[index].runtime_transform_writable)
    }

    pub fn apply(
        &mut self,
        components: &mut ComponentAccess<'_>,
        entity: EntityId,
        before: &EntityProperties,
        after: &EntityProperties,
        movement: Option<[f32; 3]>,
    ) -> Result<()> {
        let translation = movement.unwrap_or(after.translation);
        if translation == before.translation
            && after.rotation == before.rotation
            && after.scale == before.scale
        {
            return Ok(());
        }
        let next = LocalTransform {
            translation: Vec3::from_array(translation),
            rotation: after.rotation,
            scale: Vec3::from_array(after.scale),
        };
        self.validate_branch(components, entity, next)?;
        components.get_mut::<Pose>(entity)?.current = next;
        Ok(())
    }

    pub fn apply_referenced(
        &mut self,
        components: &mut ComponentAccess<'_>,
        edits: &[(EntityId, LocalTransform)],
    ) -> Result<()> {
        self.replacements.extend(edits.iter().copied());
        let result = (|| {
            ensure!(
                self.replacements.len() == edits.len(),
                "duplicate target transform in script update"
            );
            for &(id, next) in edits {
                let index = *self
                    .indices
                    .get(&id)
                    .context("script transform target is outside this scene")?;
                components.get::<Pose>(id)?;
                let mut ancestor = self.links[index].parent;
                let mut covered = false;
                while let Some(index) = ancestor {
                    if self.replacements.contains_key(&self.links[index].entity) {
                        covered = true;
                        break;
                    }
                    ancestor = self.links[index].parent;
                }
                if !covered {
                    self.validate_branch(components, id, next)?;
                }
            }
            for &(id, next) in edits {
                components.get_mut::<Pose>(id)?.current = next;
            }
            Ok(())
        })();
        self.replacements.clear();
        result
    }

    fn validate_branch(
        &mut self,
        components: &mut ComponentAccess<'_>,
        entity: EntityId,
        next: LocalTransform,
    ) -> Result<()> {
        let index = self.indices[&entity];
        self.ancestors.clear();
        let mut parent = self.links[index].parent;
        while let Some(node) = parent {
            self.ancestors.push(node);
            parent = self.links[node].parent;
        }
        let mut parent_world = Mat4::IDENTITY;
        for &node in self.ancestors.iter().rev() {
            parent_world *= matrix(components.get::<Pose>(self.links[node].entity)?.current);
        }
        self.pending.clear();
        self.pending.push((index, parent_world * matrix(next)));
        while let Some((node, world)) = self.pending.pop() {
            ensure!(
                valid_world_transform(world),
                "script edit would produce an out-of-range or singular world transform"
            );
            if let Some(check) = &self.visual_constraint {
                let link = &self.links[node];
                check(
                    link.entity,
                    link.indexed_prefab_rest.as_deref(),
                    link.local_visual.apply(world),
                )?;
            }
            let mut child = self.links[node].first_child;
            while let Some(i) = child {
                let link = &self.links[i];
                let local = match self.replacements.get(&link.entity) {
                    Some(&replacement) => replacement,
                    None => components.get::<Pose>(link.entity)?.current,
                };
                self.pending.push((i, world * matrix(local)));
                child = link.next_sibling;
            }
        }
        Ok(())
    }
}

fn matrix(local: LocalTransform) -> Mat4 {
    Mat4::from_scale_rotation_translation(local.scale, local.rotation, local.translation)
}
