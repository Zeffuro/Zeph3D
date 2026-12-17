use anyhow::{Result, ensure};
use glam::{Mat4, Vec3};

use super::{DrawInstance, EntityId, Extraction, LocalTransform, Pose, Runtime, Spin};

pub struct StaticTransformEdit {
    roots: Vec<(EntityId, LocalTransform)>,
    node_count: usize,
    draw_count: usize,
    branches: Vec<Branch>,
    globals: Vec<Mat4>,
    instances: Vec<DrawInstance>,
}

struct Branch {
    index: usize,
    parent: Parent,
    local: Local,
    draw: Option<usize>,
}

enum Parent {
    Scene,
    Unchanged(usize),
    Updated(usize),
}

enum Local {
    Unchanged {
        expected: LocalTransform,
        matrix: Mat4,
    },
    Updated(usize),
}

impl StaticTransformEdit {
    pub fn single_draw(&self) -> Option<usize> {
        let mut draws = self.branches.iter().filter_map(|branch| branch.draw);
        let first = draws.next()?;
        draws.next().is_none().then_some(first)
    }
}

impl LocalTransform {
    pub(super) fn same_bits(self, other: Self) -> bool {
        self.translation.to_array().map(f32::to_bits)
            == other.translation.to_array().map(f32::to_bits)
            && self.rotation.to_array().map(f32::to_bits)
                == other.rotation.to_array().map(f32::to_bits)
            && self.scale.to_array().map(f32::to_bits) == other.scale.to_array().map(f32::to_bits)
    }

    fn static_matrix(self) -> Mat4 {
        self.interpolated_matrix(self, 1.0)
    }
}

impl Runtime {
    /// Prepare a root pose edit on a static scene sampled at its current pose.
    pub fn prepare_static_transform_edit(
        &self,
        roots: &[(EntityId, LocalTransform)],
    ) -> Option<StaticTransformEdit> {
        let extraction = self.resources.get::<Extraction>()?;
        if extraction.sampled_alpha != Some(1.0) || roots.is_empty() {
            return None;
        }
        let mut root_indices = vec![None; extraction.nodes.len()];
        for (root, &(entity, local)) in roots.iter().enumerate() {
            let index = *extraction.indices.get(&entity)?;
            if root_indices[index].replace(root).is_some()
                || !local.same_bits(self.world.get::<Pose>(entity).ok()?.current)
            {
                return None;
            }
        }
        let mut draw = 0;
        let mut branch_indices = vec![None; extraction.nodes.len()];
        let mut branches = Vec::new();
        let mut has_draw = false;
        for (index, node) in extraction.nodes.iter().enumerate() {
            let draw_index = (node.extracted_visible && node.visual.is_some()).then(|| {
                let slot = draw;
                draw += 1;
                slot
            });
            let parent_branch = node.parent.and_then(|parent| branch_indices[parent]);
            if root_indices[index].is_none() && parent_branch.is_none() {
                continue;
            }
            if !node.extracted_visible || self.world.get::<Spin>(node.entity).is_ok() {
                return None;
            }
            let pose = self.world.get::<Pose>(node.entity).ok()?;
            if !pose.current.same_bits(pose.previous) {
                return None;
            }
            let parent = match (node.parent, parent_branch) {
                (_, Some(branch)) => Parent::Updated(branch),
                (Some(index), None) => Parent::Unchanged(index),
                (None, None) => Parent::Scene,
            };
            let local = root_indices[index].map_or_else(
                || Local::Unchanged {
                    expected: pose.current,
                    matrix: pose.current.static_matrix(),
                },
                Local::Updated,
            );
            has_draw |= draw_index.is_some();
            branch_indices[index] = Some(branches.len());
            branches.push(Branch {
                index,
                parent,
                local,
                draw: draw_index,
            });
        }
        has_draw.then(|| StaticTransformEdit {
            roots: roots.to_vec(),
            node_count: extraction.nodes.len(),
            draw_count: draw,
            globals: Vec::with_capacity(branches.len()),
            instances: Vec::with_capacity(draw),
            branches,
        })
    }

    /// Check candidate draws before publishing their poses and extraction at the current time.
    pub fn edit_static_transforms<T>(
        &mut self,
        edit: &mut StaticTransformEdit,
        locals: &[LocalTransform],
        prepare: impl FnOnce(&[DrawInstance]) -> Result<T>,
    ) -> Result<Option<T>> {
        let mut extraction = self
            .resources
            .get_mut::<Extraction>()
            .expect("extraction resource");
        if locals.len() != edit.roots.len()
            || extraction.sampled_alpha != Some(1.0)
            || extraction.nodes.len() != edit.node_count
            || extraction.render_world.instances.len() != edit.draw_count
            || !edit.roots.iter().all(|&(entity, previous)| {
                self.world.get::<Pose>(entity).is_ok_and(|pose| {
                    pose.current.same_bits(previous) && pose.previous.same_bits(previous)
                })
            })
        {
            return Ok(None);
        }
        ensure!(
            locals.iter().all(|local| {
                local.translation.is_finite()
                    && local.rotation.is_normalized()
                    && local.scale.is_finite()
                    && local.scale.cmpne(Vec3::ZERO).all()
            }),
            "invalid static transform"
        );
        edit.instances
            .clone_from(&extraction.render_world.instances);
        edit.globals.clear();
        for branch in &edit.branches {
            let node = &extraction.nodes[branch.index];
            if !node.extracted_visible || !node.visible {
                return Ok(None);
            }
            let parent = match branch.parent {
                Parent::Scene => Mat4::IDENTITY,
                Parent::Unchanged(index) => extraction.nodes[index].global,
                Parent::Updated(index) => edit.globals[index],
            };
            let local = match branch.local {
                Local::Unchanged { expected, matrix } => {
                    if !self.world.get::<Pose>(node.entity).is_ok_and(|pose| {
                        pose.current.same_bits(expected) && pose.previous.same_bits(expected)
                    }) {
                        return Ok(None);
                    }
                    matrix
                }
                Local::Updated(root) => locals[root].static_matrix(),
            };
            let global = parent * local;
            ensure!(global.is_finite(), "invalid static world transform");
            edit.globals.push(global);
            if let Some(draw) = branch.draw {
                let instance = &mut edit.instances[draw];
                if instance.entity != node.entity {
                    return Ok(None);
                }
                instance.transform = node.visual_transform(global);
            }
        }
        let prepared = prepare(&edit.instances)?;
        extraction.dirty = true;
        extraction.root_keys.clear();
        for ((entity, previous), &local) in edit.roots.iter_mut().zip(locals) {
            let mut pose = self
                .world
                .get_mut::<Pose>(*entity)
                .expect("validated static pose");
            pose.previous = local;
            pose.current = local;
            pose.offset = local.rotation;
            *previous = local;
        }
        for (branch, &global) in edit.branches.iter().zip(&edit.globals) {
            extraction.nodes[branch.index].global = global;
        }
        std::mem::swap(&mut extraction.render_world.instances, &mut edit.instances);
        Ok(Some(prepared))
    }
}
