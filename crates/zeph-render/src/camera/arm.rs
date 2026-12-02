use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result};
use glam::{Mat3, Mat4, Quat, Vec3};
use zeph_physics::{PhysicsWorld3d, sphere_cast_box};
use zeph_scene::FIXED_HZ;

use super::{CameraCollisionSource, CameraFollow};
use crate::{CollisionLayer, EntityScene, Scene, TerrainSettings};

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ObstacleBox {
    pub(crate) center: Vec3,
    pub(crate) rotation: Quat,
    pub(crate) half_extents: Vec3,
}

impl ObstacleBox {
    fn at(half_extents: Vec3, (model, rotation): (Mat4, Quat)) -> Self {
        let basis = Mat3::from_quat(rotation).transpose() * Mat3::from_mat4(model);
        // Enclose a box even when a rotated child inherits nonuniform scale.
        let half_extents = basis.x_axis.abs() * half_extents.x
            + basis.y_axis.abs() * half_extents.y
            + basis.z_axis.abs() * half_extents.z;
        Self {
            center: model.w_axis.truncate(),
            rotation,
            half_extents,
        }
    }

    fn hierarchy(pose: (Mat4, Quat)) -> Self {
        const ORTHOGONAL_TOLERANCE: f32 = 2e-5;
        let linear = Mat3::from_mat4(pose.0);
        let half_extents = Vec3::new(
            linear.x_axis.length(),
            linear.y_axis.length(),
            linear.z_axis.length(),
        );
        let mut basis = linear * Mat3::from_diagonal(half_extents.recip());
        if !(basis.transpose() * basis).abs_diff_eq(Mat3::IDENTITY, ORTHOGONAL_TOLERANCE) {
            return Self::at(Vec3::ONE, pose);
        }
        // A centered box has the same volume after either direction of an axis is chosen.
        if basis.determinant() < 0.0 {
            basis.x_axis = -basis.x_axis;
        }
        Self {
            center: pose.0.w_axis.truncate(),
            rotation: Quat::from_mat3(&basis).normalize(),
            half_extents,
        }
    }

    pub(crate) fn cast(self, origin: Vec3, delta: Vec3, radius: f32) -> Option<f32> {
        sphere_cast_box(
            origin,
            delta,
            radius,
            self.center,
            self.rotation,
            self.half_extents,
        )
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ObstacleShape {
    LocalBox(Vec3),
    HierarchyBox,
}

impl ObstacleShape {
    pub(crate) fn at(self, pose: (Mat4, Quat)) -> ObstacleBox {
        match self {
            Self::LocalBox(half_extents) => ObstacleBox::at(half_extents, pose),
            Self::HierarchyBox => ObstacleBox::hierarchy(pose),
        }
    }
}

pub(crate) fn sweep_obstacles(
    boxes: impl Iterator<Item = ObstacleBox>,
    terrain: Option<&PhysicsWorld3d>,
    origin: Vec3,
    delta: Vec3,
    radius: f32,
) -> Option<f32> {
    let terrain_hit = terrain.and_then(|world| {
        let distance = delta.length();
        world
            .sphere_cast(origin, delta, distance, radius, u32::MAX)
            .ok()
            .flatten()
            .map(|hit| hit.distance / distance)
    });
    boxes
        .filter_map(|obstacle| obstacle.cast(origin, delta, radius))
        .chain(terrain_hit)
        .min_by(f32::total_cmp)
}

#[derive(Default)]
pub(crate) struct CameraBlockers {
    pub(crate) boxes: Vec<usize>,
    pub(crate) terrain: bool,
}

#[derive(Default)]
pub(crate) struct TerrainProbeCache(Mutex<Option<(TerrainSettings, Arc<PhysicsWorld3d>)>>);

impl fmt::Debug for TerrainProbeCache {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TerrainProbeCache")
            .finish_non_exhaustive()
    }
}

impl TerrainProbeCache {
    pub(crate) fn get(&self, terrain: &TerrainSettings) -> Result<Arc<PhysicsWorld3d>> {
        let mut cached = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("camera terrain cache poisoned"))?;
        if let Some((settings, probe)) = cached.as_ref()
            && settings == terrain
        {
            return Ok(Arc::clone(probe));
        }
        terrain.validate_geometry()?;
        let mut world = PhysicsWorld3d::new(Vec3::ZERO, 1.0 / FIXED_HZ as f32)?;
        // Each view resolves layer membership before using the shared terrain probe.
        terrain.insert_collider(&mut world, u32::MAX)?;
        world.step();
        let probe = Arc::new(world);
        *cached = Some((terrain.clone(), Arc::clone(&probe)));
        Ok(probe)
    }
}

pub(crate) struct SceneObstacles<'a> {
    scene: &'a EntityScene,
    boxes: Vec<SceneObstacle>,
    terrain_membership: u32,
    order: Vec<usize>,
    parents: Vec<Option<usize>>,
}

struct SceneObstacle {
    entity: usize,
    shape: ObstacleShape,
    source: CameraCollisionSource,
    membership: u32,
}

impl<'a> SceneObstacles<'a> {
    pub(crate) fn new(
        scene: &'a EntityScene,
        layers: &[CollisionLayer],
        sources: impl Iterator<Item = CameraCollisionSource> + Clone,
    ) -> Result<Self> {
        let marked = sources
            .clone()
            .any(|source| source == CameraCollisionSource::CameraObstacles);
        let mut sources = sources;
        let solid_requested = sources.any(|source| source == CameraCollisionSource::SolidColliders);
        let solids = if solid_requested && let Some(character) = &scene.character {
            character
                .colliders
                .iter()
                .filter(|collider| !collider.trigger)
                .map(|collider| {
                    Ok((
                        collider.entity.as_str(),
                        character.resolve_box_membership(collider, layers)?,
                    ))
                })
                .collect::<Result<HashMap<_, _>>>()?
        } else {
            HashMap::new()
        };
        let terrain_membership = if solid_requested && scene.terrain.is_some() {
            scene.character.as_ref().map_or(Ok(u32::MAX), |character| {
                character.resolve_terrain_membership(layers)
            })?
        } else {
            0
        };
        let mut boxes = Vec::new();
        for (index, entity) in scene.entities.iter().enumerate() {
            if marked && let Some(half_extents) = entity.components.camera_obstacle() {
                boxes.push(SceneObstacle {
                    entity: index,
                    shape: ObstacleShape::LocalBox(half_extents),
                    source: CameraCollisionSource::CameraObstacles,
                    membership: u32::MAX,
                });
            }
            let membership = if solid_requested && entity.components.has_box_collider_3d() {
                Some(u32::MAX)
            } else {
                solids.get(entity.id.as_str()).copied()
            };
            if let Some(membership) = membership
                && membership != 0
            {
                boxes.push(SceneObstacle {
                    entity: index,
                    shape: if entity.parent.is_some() && entity.components.has_box_collider_3d() {
                        ObstacleShape::HierarchyBox
                    } else {
                        ObstacleShape::LocalBox(Vec3::ONE)
                    },
                    source: CameraCollisionSource::SolidColliders,
                    membership,
                });
            }
        }
        let (order, parents) = if boxes.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            scene.layout()?
        };
        Ok(Self {
            scene,
            boxes,
            terrain_membership,
            order,
            parents,
        })
    }

    pub(crate) fn terrain_probe(&self, scene: &Scene) -> Result<Arc<PhysicsWorld3d>> {
        let terrain = self
            .scene
            .terrain
            .as_ref()
            .context("missing camera terrain")?;
        scene.camera_terrain_probe.get(terrain)
    }

    pub(crate) fn boxes(&self) -> impl Iterator<Item = (&str, ObstacleShape)> {
        self.boxes.iter().map(|obstacle| {
            (
                self.scene.entities[obstacle.entity].id.as_str(),
                obstacle.shape,
            )
        })
    }

    pub(crate) fn blockers(
        &self,
        settings: &CameraFollow,
        mount: Option<&str>,
        layers: &[CollisionLayer],
    ) -> Result<CameraBlockers> {
        let Some(collision) = settings.collision else {
            return Ok(CameraBlockers::default());
        };
        let mask = match collision.source {
            CameraCollisionSource::CameraObstacles => u32::MAX,
            CameraCollisionSource::SolidColliders => settings.resolve_obstruction_mask(layers)?,
        };
        let terrain = collision.source == CameraCollisionSource::SolidColliders
            && self.terrain_membership & mask != 0;
        if self.boxes.is_empty() || mask == 0 {
            return Ok(CameraBlockers {
                terrain,
                ..Default::default()
            });
        }
        let entity_index = |id| {
            self.scene
                .entities
                .iter()
                .position(|entity| Some(entity.id.as_str()) == id)
        };
        let follow = entity_index(settings.follow.as_deref());
        let mount = entity_index(mount);
        let boxes = self
            .boxes
            .iter()
            .enumerate()
            .filter(|(_, obstacle)| {
                obstacle.source == collision.source
                    && obstacle.membership & mask != 0
                    && std::iter::successors(Some(obstacle.entity), |&node| self.parents[node])
                        .all(|node| Some(node) != follow && Some(node) != mount)
            })
            .map(|(slot, _)| slot)
            .collect();
        Ok(CameraBlockers { boxes, terrain })
    }

    pub(crate) fn authored_boxes(&self, blockers: &[usize]) -> Vec<ObstacleBox> {
        if blockers.is_empty() {
            return Vec::new();
        }
        let world = self.scene.authored_world_poses(&self.order, &self.parents);
        blockers
            .iter()
            .map(|&index| {
                let obstacle = &self.boxes[index];
                obstacle.shape.at(world[obstacle.entity])
            })
            .collect()
    }
}
