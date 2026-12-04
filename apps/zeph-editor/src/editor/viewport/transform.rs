use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use glam::{DMat3, DQuat, DVec3, EulerRot, Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use zeph_render::editing::EditCommand;
use zeph_render::{EntityScene, EntityTransform, EntityWorldTransforms};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::editor) enum TransformTool {
    #[default]
    Select,
    Move,
    Rotate,
    Scale,
}

impl TransformTool {
    pub fn action(self) -> &'static str {
        use crate::editor::actions::{TOOL_MOVE, TOOL_ROTATE, TOOL_SCALE, TOOL_SELECT};
        match self {
            Self::Select => TOOL_SELECT,
            Self::Move => TOOL_MOVE,
            Self::Rotate => TOOL_ROTATE,
            Self::Scale => TOOL_SCALE,
        }
    }

    pub fn from_action(id: &str) -> Option<Self> {
        [Self::Select, Self::Move, Self::Rotate, Self::Scale]
            .into_iter()
            .find(|tool| tool.action() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::Move => "Move",
            Self::Rotate => "Rotate",
            Self::Scale => "Scale",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::editor) enum TransformSpace {
    #[default]
    World,
    Local,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::editor) enum TransformPivot {
    #[default]
    Active,
    Median,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(in crate::editor) struct SnapSettings {
    pub enabled: bool,
    pub translation: f32,
    pub rotation_degrees: f32,
    pub scale: f32,
}

impl Default for SnapSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            translation: 0.25,
            rotation_degrees: 15.0,
            scale: 0.1,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(in crate::editor) struct TransformSettings {
    pub tool: TransformTool,
    pub space: TransformSpace,
    pub pivot: TransformPivot,
    pub snap: SnapSettings,
}

impl TransformSettings {
    pub fn validate(self) -> Result<()> {
        ensure!(
            [
                self.snap.translation,
                self.snap.rotation_degrees,
                self.snap.scale
            ]
            .into_iter()
            .all(positive_finite),
            "Snap increments must be finite and positive"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::editor) enum TransformOperation {
    Translate { delta: [f32; 3] },
    Rotate { axis: usize, degrees: f32 },
    Scale { factors: [f32; 3] },
}

impl TransformOperation {
    pub fn tool(self) -> TransformTool {
        match self {
            Self::Translate { .. } => TransformTool::Move,
            Self::Rotate { .. } => TransformTool::Rotate,
            Self::Scale { .. } => TransformTool::Scale,
        }
    }
}

pub(super) struct Target {
    pub pivot: DVec3,
    basis: DMat3,
    local_scale: bool,
    scale_gizmo_basis: Option<DMat3>,
    roots: Vec<Root>,
}

struct Root {
    id: String,
    initial: EntityTransform,
    world_position: DVec3,
    parent: DMat3,
    inverse_parent: DMat3,
}

impl Target {
    #[cfg(test)]
    pub fn new(
        scene: &EntityScene,
        active: &str,
        selected: &[String],
        settings: TransformSettings,
    ) -> Result<Self> {
        Self::with_attachments(scene, active, selected, settings, |_| None)
    }

    pub fn with_attachments(
        scene: &EntityScene,
        active: &str,
        selected: &[String],
        settings: TransformSettings,
        attachment: impl Fn(&str) -> Option<(EntityWorldTransforms, Quat)>,
    ) -> Result<Self> {
        let members: HashSet<_> = selected.iter().map(String::as_str).collect();
        ensure!(
            members.contains(active),
            "The active entity is no longer selected"
        );
        let entities: HashMap<_, _> = scene
            .entities
            .iter()
            .map(|entity| (entity.id.as_str(), entity))
            .collect();
        let transforms = |id| {
            let entity = entities
                .get(id)
                .with_context(|| format!("Selected entity {id:?} no longer exists"))?;
            if entity
                .components
                .bone_trigger_3d()
                .and_then(|trigger| trigger.joint.as_ref())
                .is_some()
            {
                attachment(id)
                    .map(|(pose, rotation)| (pose, Some(rotation)))
                    .context("The assigned joint has no current visible pose")
            } else {
                Ok((world_transforms(scene, id)?, None))
            }
        };
        let (active_world, joint_rotation) = transforms(active)?;
        let basis = if settings.space == TransformSpace::Local {
            let rotation = joint_rotation.map_or_else(
                || {
                    let mut rotation = DQuat::IDENTITY;
                    let mut current = Some(active);
                    while let Some(id) = current {
                        let entity = entities[id];
                        let [x, y, z] = entity.transform.rotation_degrees.map(f32::to_radians);
                        rotation = DQuat::from_euler(EulerRot::XYZ, x.into(), y.into(), z.into())
                            * rotation;
                        current = entity.parent.as_deref();
                    }
                    rotation.normalize()
                },
                |rotation| rotation.as_dquat().normalize(),
            );
            DMat3::from_quat(rotation)
        } else {
            DMat3::IDENTITY
        };

        let mut roots = Vec::new();
        for id in selected {
            let entity = entities
                .get(id.as_str())
                .with_context(|| format!("Selected entity {id:?} no longer exists"))?;
            let ancestors = std::iter::successors(entity.parent.as_deref(), |ancestor| {
                entities[*ancestor].parent.as_deref()
            });
            if ancestors
                .into_iter()
                .any(|ancestor| members.contains(ancestor))
            {
                continue;
            }
            let transforms = if id == active {
                active_world
            } else {
                transforms(id)?.0
            };
            let parent = Mat3::from_mat4(transforms.parent).as_dmat3();
            let inverse_parent = parent.inverse();
            ensure!(
                inverse_parent.is_finite(),
                "Entity {id:?} has a singular parent transform"
            );
            roots.push(Root {
                id: id.clone(),
                initial: entity.transform,
                world_position: transforms.world.w_axis.truncate().as_dvec3(),
                parent,
                inverse_parent,
            });
        }
        ensure!(!roots.is_empty(), "No selected roots to transform");
        let pivot = match settings.pivot {
            TransformPivot::Active => active_world.world.w_axis.truncate().as_dvec3(),
            TransformPivot::Median => {
                roots.iter().map(|root| root.world_position).sum::<DVec3>() / roots.len() as f64
            }
        };
        let mut local_scale = false;
        let mut scale_gizmo_basis = None;
        if let [root] = roots.as_slice() {
            local_scale = settings.space == TransformSpace::Local && root.id == active;
            if settings.tool == TransformTool::Scale {
                let world_axes = root.parent * local_rotation(root.initial.rotation_degrees);
                let axes = DMat3::from_cols(
                    world_axes.x_axis.normalize(),
                    world_axes.y_axis.normalize(),
                    world_axes.z_axis.normalize(),
                );
                if local_scale
                    || (settings.space == TransformSpace::World && !scale_axes_align(basis, axes))
                {
                    scale_gizmo_basis = Some(axes);
                }
            }
        }
        Ok(Self {
            pivot,
            basis,
            local_scale,
            scale_gizmo_basis,
            roots,
        })
    }

    pub fn gizmo_basis(&self) -> DMat3 {
        self.scale_gizmo_basis.unwrap_or(self.basis)
    }

    pub fn uses_local_scale_gizmo(&self) -> bool {
        self.scale_gizmo_basis.is_some()
    }

    pub fn prepare(&self, operation: TransformOperation, snap: SnapSettings) -> Result<Edit> {
        self.prepare_with_local_scale(operation, snap, self.local_scale)
    }

    pub fn prepare_gizmo(&self, operation: TransformOperation, snap: SnapSettings) -> Result<Edit> {
        self.prepare_with_local_scale(operation, snap, self.uses_local_scale_gizmo())
    }

    fn prepare_with_local_scale(
        &self,
        operation: TransformOperation,
        snap: SnapSettings,
        local_scale: bool,
    ) -> Result<Edit> {
        match operation {
            TransformOperation::Translate { delta } => {
                let delta = snapped_vector(delta, 0.0, snap.enabled, snap.translation);
                ensure!(delta.is_finite(), "Move delta must be finite");
                Ok(Edit::Move(self.basis * delta))
            }
            TransformOperation::Rotate { axis, degrees } => {
                ensure!(axis < 3, "Rotation axis must be 0, 1 or 2");
                ensure!(degrees.is_finite(), "Rotation angle must be finite");
                let angle = snap_value(degrees.into(), snap.enabled, snap.rotation_degrees)
                    .rem_euclid(360.0)
                    .to_radians();
                Ok(Edit::Deform {
                    linear: DMat3::from_axis_angle(self.basis.col(axis), angle),
                    uniform_scale: None,
                })
            }
            TransformOperation::Scale { factors } => {
                ensure!(
                    factors.into_iter().all(positive_finite),
                    "Scale factors must be finite and positive"
                );
                let factors = snapped_vector(factors, 1.0, snap.enabled, snap.scale);
                ensure!(
                    factors.is_finite() && factors.min_element() > 0.0,
                    "Snapped scale factors must be finite and positive"
                );
                let uniform = factors.x == factors.y && factors.x == factors.z;
                if local_scale && !uniform {
                    return Ok(Edit::LocalScale(factors));
                }
                let diagonal = DMat3::from_diagonal(factors);
                Ok(Edit::Deform {
                    linear: if uniform {
                        diagonal
                    } else {
                        self.basis * diagonal * self.basis.transpose()
                    },
                    uniform_scale: uniform.then_some(factors.x),
                })
            }
        }
    }

    pub fn commands(&self, scene: &str, edit: Edit) -> Result<Vec<EditCommand>> {
        let mut commands = Vec::new();
        for root in &self.roots {
            let transform = root
                .apply(self.pivot, edit)
                .with_context(|| format!("Transform entity {:?}", root.id))?;
            if transform != root.initial {
                commands.push(EditCommand::SetEntityTransform {
                    scene: scene.to_owned(),
                    entity: root.id.clone(),
                    transform,
                });
            }
        }
        Ok(commands)
    }

    pub fn root_ids(&self) -> impl Iterator<Item = &str> {
        self.roots.iter().map(|root| root.id.as_str())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Edit {
    Move(DVec3),
    LocalScale(DVec3),
    Deform {
        linear: DMat3,
        uniform_scale: Option<f64>,
    },
}

impl Edit {
    pub fn is_identity(self) -> bool {
        match self {
            Self::Move(delta) => delta == DVec3::ZERO,
            Self::LocalScale(factors) => factors == DVec3::ONE,
            Self::Deform { linear, .. } => linear == DMat3::IDENTITY,
        }
    }
}

impl Root {
    fn apply(&self, pivot: DVec3, edit: Edit) -> Result<EntityTransform> {
        let mut result = self.initial;
        let mut scale_factors = DVec3::ONE;
        let local_delta = match edit {
            Edit::Move(delta) => self.inverse_parent * delta,
            Edit::LocalScale(factors) => {
                scale_factors = factors;
                let offset = self.inverse_parent * (self.world_position - pivot);
                let rotation = local_rotation(result.rotation_degrees);
                rotation * ((factors - DVec3::ONE) * (rotation.inverse() * offset))
            }
            Edit::Deform {
                linear,
                uniform_scale,
            } => {
                if linear == DMat3::IDENTITY {
                    return Ok(result);
                }
                if let Some(scale) = uniform_scale {
                    scale_factors = DVec3::splat(scale);
                } else {
                    let initial_rotation = local_rotation(result.rotation_degrees);
                    let initial_linear = initial_rotation
                        * DMat3::from_diagonal(Vec3::from_array(result.scale).as_dvec3());
                    let local = self.inverse_parent * linear * self.parent * initial_linear;
                    result = result.with_local_linear(local)?;
                }
                self.inverse_parent * ((linear - DMat3::IDENTITY) * (self.world_position - pivot))
            }
        };
        if scale_factors != DVec3::ONE {
            result.scale = (Vec3::from_array(result.scale).as_dvec3() * scale_factors)
                .as_vec3()
                .to_array();
        }
        if local_delta != DVec3::ZERO {
            result.translation = (Vec3::from_array(result.translation).as_dvec3() + local_delta)
                .as_vec3()
                .to_array();
        }
        ensure!(
            result.translation.into_iter().all(f32::is_finite)
                && result
                    .scale
                    .into_iter()
                    .all(|value| value.is_finite() && value != 0.0),
            "Result requires finite translation and finite nonzero scale"
        );
        Ok(result)
    }
}

fn scale_axes_align(basis: DMat3, local_axes: DMat3) -> bool {
    // Independent world-axis scaling preserves local TRS only for aligned axes.
    const ALIGNMENT_TOLERANCE: f64 = 1.0e-6;
    (0..3).all(|axis| {
        (0..3).any(|local| {
            basis
                .col(axis)
                .cross(local_axes.col(local))
                .length_squared()
                <= ALIGNMENT_TOLERANCE * ALIGNMENT_TOLERANCE
        })
    })
}

fn world_transforms(scene: &EntityScene, entity: &str) -> Result<EntityWorldTransforms> {
    scene
        .world_transforms(entity)?
        .with_context(|| format!("No world transform for entity {entity:?}"))
}

fn positive_finite(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

fn snap_value(value: f64, enabled: bool, step: f32) -> f64 {
    if enabled {
        let step = f64::from(step);
        (value / step).round() * step
    } else {
        value
    }
}

fn snapped_vector(input: [f32; 3], origin: f64, enabled: bool, step: f32) -> DVec3 {
    DVec3::from_array(
        input.map(|value| origin + snap_value(f64::from(value) - origin, enabled, step)),
    )
}

fn local_rotation(degrees: [f32; 3]) -> DMat3 {
    let [x, y, z] = degrees.map(f32::to_radians);
    Mat3::from_quat(Quat::from_euler(EulerRot::XYZ, x, y, z)).as_dmat3()
}
