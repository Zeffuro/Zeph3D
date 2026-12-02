use anyhow::{Result, ensure};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
use zeph_gameplay::{
    OutlineStyle,
    properties::{EntityProperties, valid_world_transform},
};
use zeph_schedule::ComponentAccess;

use crate::{EntityId, Extraction, LocalTransform, Pose, Runtime, script_state::ScriptState};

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
}

impl Runtime {
    pub(super) fn refresh_property_hierarchy(&mut self) {
        if self.property_topology != TopologyState::Dirty {
            return;
        }
        let hierarchy = TransformHierarchy::from_scene(
            &self
                .resources
                .get::<Extraction>()
                .expect("scene extraction"),
        );
        self.resources
            .get_mut::<ScriptState>()
            .expect("registered property script")
            .hierarchy = hierarchy;
        self.property_topology = TopologyState::Ready;
    }
}

struct Link {
    entity: EntityId,
    parent: Option<usize>,
    first_child: Option<usize>,
    next_sibling: Option<usize>,
}

#[derive(Default)]
pub(super) struct TransformHierarchy {
    indices: HashMap<EntityId, usize>,
    links: Vec<Link>,
    ancestors: Vec<usize>,
    pending: Vec<(usize, Mat4)>,
    replacements: HashMap<EntityId, LocalTransform>,
}

impl TransformHierarchy {
    fn from_scene(scene: &Extraction) -> Self {
        let mut links: Vec<Link> = Vec::with_capacity(scene.nodes.len());
        for node in &scene.nodes {
            let index = links.len();
            let next_sibling = node
                .parent
                .and_then(|parent| links[parent].first_child.replace(index));
            links.push(Link {
                entity: node.entity,
                parent: node.parent,
                first_child: None,
                next_sibling,
            });
        }
        Self {
            indices: scene.indices.clone(),
            links,
            ..Self::default()
        }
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
                let mut ancestor = self.links[self.indices[&id]].parent;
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
