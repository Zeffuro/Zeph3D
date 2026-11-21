use std::collections::{HashMap, VecDeque};

use anyhow::{Context, Result, ensure};
use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;
use zeph_scene::LocalTransform;

const MAX_ENTITIES: usize = 128;
const MAX_WORLD_COMPONENT: f32 = 1_000_000.0;

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct EntityScene {
    pub entities: Vec<Entity>,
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
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EntityVisual {
    Cube,
    Mesh { asset: AssetId },
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct EntityTransform {
    pub translation: [f32; 3],
    pub rotation_degrees: [f32; 3],
    pub scale: [f32; 3],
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
                    .all(|value| value.is_finite() && *value > 0.0),
            "transform requires finite values and positive scale"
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
    pub(crate) fn validate(&self) -> Result<()> {
        let (order, parents) = self.layout()?;
        let mut world = vec![Mat4::IDENTITY; self.entities.len()];
        for index in order {
            let entity = &self.entities[index];
            ensure!(
                !entity.name.trim().is_empty()
                    && entity.name.chars().count() <= 120
                    && !entity.name.chars().any(char::is_control),
                "invalid name for entity {:?}",
                entity.id
            );
            let local = entity
                .transform
                .matrix()
                .with_context(|| format!("entity {:?}", entity.id))?;
            let matrix = parents[index].map_or(local, |parent| world[parent] * local);
            let linear = Mat3::from_mat4(matrix);
            let determinant = linear.determinant();
            ensure!(
                matrix
                    .to_cols_array()
                    .into_iter()
                    .all(|v| v.abs() <= MAX_WORLD_COMPONENT)
                    && determinant.is_finite()
                    && determinant != 0.0
                    && linear
                        .inverse()
                        .to_cols_array()
                        .into_iter()
                        .all(|v| v.abs() <= MAX_WORLD_COMPONENT),
                "entity {:?} has an out-of-range or singular world transform",
                entity.id
            );
            world[index] = matrix;
        }
        Ok(())
    }

    pub(crate) fn ordered(&self) -> Result<Vec<usize>> {
        Ok(self.layout()?.0)
    }

    pub(crate) fn mesh_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.entities
            .iter()
            .filter_map(|entity| match &entity.visual {
                Some(EntityVisual::Mesh { asset }) => Some(asset),
                _ => None,
            })
    }

    fn layout(&self) -> Result<(Vec<usize>, Vec<Option<usize>>)> {
        ensure!(
            self.entities.len() <= MAX_ENTITIES,
            "entity scene is limited to {MAX_ENTITIES} entities"
        );
        let mut indices = HashMap::with_capacity(self.entities.len());
        for (index, entity) in self.entities.iter().enumerate() {
            let id = entity.id.as_str();
            ensure!(
                !id.is_empty()
                    && id.len() <= 64
                    && id.bytes().all(|b| b.is_ascii_lowercase()
                        || b.is_ascii_digit()
                        || matches!(b, b'-' | b'_')),
                "invalid entity ID {id:?}"
            );
            ensure!(
                indices.insert(id, index).is_none(),
                "duplicate entity ID {id:?}"
            );
        }
        let mut children = vec![Vec::new(); self.entities.len()];
        let mut pending = VecDeque::new();
        let mut parents = Vec::with_capacity(self.entities.len());
        for (index, entity) in self.entities.iter().enumerate() {
            if let Some(parent) = entity.parent.as_deref() {
                let parent = *indices.get(parent).with_context(|| {
                    format!("missing parent {parent:?} for entity {:?}", entity.id)
                })?;
                children[parent].push(index);
                parents.push(Some(parent));
            } else {
                pending.push_back(index);
                parents.push(None);
            }
        }
        let mut ordered = Vec::with_capacity(self.entities.len());
        while let Some(index) = pending.pop_front() {
            ordered.push(index);
            pending.extend(children[index].iter().copied());
        }
        ensure!(
            ordered.len() == self.entities.len(),
            "entity hierarchy contains a cycle"
        );
        Ok((ordered, parents))
    }
}
