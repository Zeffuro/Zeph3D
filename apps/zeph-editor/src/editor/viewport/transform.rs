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
    pub basis: DMat3,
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
    pub fn new(
        scene: &EntityScene,
        active: &str,
        selected: &[String],
        settings: TransformSettings,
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
        let active_world = world_transforms(scene, active)?;
        let basis = if settings.space == TransformSpace::Local {
            let mut rotation = DQuat::IDENTITY;
            let mut current = Some(active);
            while let Some(id) = current {
                let entity = entities[id];
                let [x, y, z] = entity.transform.rotation_degrees.map(f32::to_radians);
                rotation =
                    DQuat::from_euler(EulerRot::XYZ, x.into(), y.into(), z.into()) * rotation;
                current = entity.parent.as_deref();
            }
            DMat3::from_quat(rotation.normalize())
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
                world_transforms(scene, id)?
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
        Ok(Self {
            pivot,
            basis,
            roots,
        })
    }

    pub fn prepare(&self, operation: TransformOperation, snap: SnapSettings) -> Result<Edit> {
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
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Edit {
    Move(DVec3),
    Deform {
        linear: DMat3,
        uniform_scale: Option<f64>,
    },
}

impl Edit {
    pub fn is_identity(self) -> bool {
        match self {
            Self::Move(delta) => delta == DVec3::ZERO,
            Self::Deform { linear, .. } => linear == DMat3::IDENTITY,
        }
    }
}

impl Root {
    fn apply(&self, pivot: DVec3, edit: Edit) -> Result<EntityTransform> {
        let mut result = self.initial;
        let world_delta = match edit {
            Edit::Move(delta) => delta,
            Edit::Deform {
                linear,
                uniform_scale,
            } => {
                if linear == DMat3::IDENTITY {
                    return Ok(result);
                }
                if let Some(scale) = uniform_scale {
                    result.scale = (Vec3::from_array(result.scale).as_dvec3() * scale)
                        .as_vec3()
                        .to_array();
                } else {
                    let initial_rotation = local_rotation(result.rotation_degrees);
                    let initial_linear = initial_rotation
                        * DMat3::from_diagonal(Vec3::from_array(result.scale).as_dvec3());
                    let local = self.inverse_parent * linear * self.parent * initial_linear;
                    result = result.with_local_linear(local)?;
                }
                (linear - DMat3::IDENTITY) * (self.world_position - pivot)
            }
        };
        if world_delta != DVec3::ZERO {
            result.translation = (Vec3::from_array(result.translation).as_dvec3()
                + self.inverse_parent * world_delta)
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
