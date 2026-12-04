use anyhow::{Context, Result, ensure};
use glam::{Mat2, Mat4, Vec2};
use zeph_physics::Shape2d;

use crate::{
    Entity, EntityScene, Projection, Scene,
    components::{BOX_COLLIDER_2D_ID, CIRCLE_COLLIDER_2D_ID, Collider2d, ColliderShape2d},
    entity_scene::world_matrix,
};

mod play;
#[cfg(test)]
mod tests;
pub(crate) use play::PhysicsScene2d;
#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) use play::SpawnBody2d;
pub use play::{BodySnapshot2d, PhysicsSnapshot2d, SensorEvent2d, SensorPhase2d};

impl Scene {
    pub fn supports_physics_2d(&self) -> bool {
        self.entities().is_some() && self.projection == Projection::Orthographic
    }

    pub(crate) fn validate_physics_2d(&self, entities: &EntityScene) -> Result<()> {
        ensure!(
            !entities.has_physics_2d() || self.supports_physics_2d(),
            "2D physics components require an orthographic XY scene"
        );
        Ok(())
    }
}

impl EntityScene {
    pub fn has_physics_2d(&self) -> bool {
        self.entities.iter().any(|entity| {
            let components = &entity.components;
            components.collider_2d().is_some()
                || components.character_body_2d().is_some()
                || components.rigid_body_2d().is_some()
                || components.top_down_movement().is_some()
        })
    }

    pub(crate) fn has_movement_2d(&self) -> bool {
        self.entities
            .iter()
            .any(|entity| movement_speed(entity).is_some() || has_dynamic_body(entity))
    }

    pub fn validate_default_collider_2d_placement<'a>(
        &'a self,
        entity: &'a Entity,
        component: &str,
        lookup: impl FnMut(&str) -> Option<&'a Entity>,
    ) -> Result<()> {
        ensure!(
            matches!(component, BOX_COLLIDER_2D_ID | CIRCLE_COLLIDER_2D_ID),
            "{component:?} is not a 2D collider"
        );
        self.validate_2d_scene_features()?;
        let mut components = entity.components.clone();
        components.set_present(component, true)?;
        let shape = components
            .collider_2d()
            .context("2D collider component is unavailable")?;
        let path = self.path_to_root(entity, lookup)?;
        let ancestors = &path[1..];
        let moving_parent = ancestors.iter().any(|parent| controls_transform(parent));
        let parent_world = ancestors.iter().rev().try_fold(None, |parent, current| {
            world_matrix(current, parent).map(Some)
        })?;
        let world = world_matrix(entity, parent_world)?;
        validate_collider_placement(entity, moving_parent, world, shape)
    }

    pub(crate) fn validate_2d_scene_features(&self) -> Result<()> {
        ensure!(
            self.character.is_none()
                && self.navigation.is_none()
                && self.duel.is_none()
                && self.terrain.is_none(),
            "2D physics components require a scene without 3D terrain, Character, Navigation, or Duel"
        );
        Ok(())
    }
}

pub(crate) fn validate_hierarchy(
    scene: &EntityScene,
    order: &[usize],
    parents: &[Option<usize>],
    worlds: &[Mat4],
) -> Result<()> {
    if !scene.has_physics_2d() {
        return Ok(());
    }
    scene.validate_2d_scene_features()?;
    let mut controlled = vec![false; scene.entities.len()];
    for &index in order {
        let entity = &scene.entities[index];
        let moving_parent = parents[index].is_some_and(|parent| controlled[parent]);
        if let Some(shape) = entity.components.collider_2d() {
            validate_collider_placement(entity, moving_parent, worlds[index], shape)?;
        }
        controlled[index] = moving_parent || controls_transform(entity);
    }
    Ok(())
}

fn has_script_or_controller(entity: &Entity) -> bool {
    let components = &entity.components;
    components.active_luau().is_some()
        || components.active_wasm().is_some()
        || components.game_components().next().is_some()
}

fn controls_transform(entity: &Entity) -> bool {
    has_script_or_controller(entity)
        || entity.components.rigid_body_2d().is_some()
        || entity.components.character_motor_3d().is_some()
        || (entity.components.rigid_body_3d().is_some() && entity.components.has_box_collider_3d())
        || entity
            .components
            .character_body_2d()
            .is_some_and(|body| body.enabled)
}

fn validate_collider_placement(
    entity: &Entity,
    moving_parent: bool,
    world: Mat4,
    shape: Collider2d,
) -> Result<()> {
    ensure!(
        !moving_parent && !has_script_or_controller(entity),
        "2D collider on {:?} needs a fixed parent and cannot share an entity with a script or a game controller",
        entity.id
    );
    ColliderPlacement::from_world(world, shape)
        .with_context(|| format!("2D collider on {:?}", entity.id))?;
    if entity.components.rigid_body_2d().is_some() {
        ensure!(
            !shape.sensor,
            "Rigid Body 2D on {:?} needs a solid collider. Turn off Sensor.",
            entity.id
        );
        // Rotation in world XY must remain representable by the parent's local transform.
        let scale = entity.transform.local().scale;
        let x = world.x_axis.truncate().length() / scale.x.abs();
        let y = world.y_axis.truncate().length() / scale.y.abs();
        ensure!(
            (x - y).abs() <= x.max(y) * 2e-5,
            "Rigid Body 2D on {:?} needs equal parent scale in the plane of rotation",
            entity.id
        );
    }
    Ok(())
}

pub(crate) fn has_dynamic_body(entity: &Entity) -> bool {
    entity.components.rigid_body_2d().is_some() && entity.components.collider_2d().is_some()
}

pub(crate) fn movement_speed(entity: &Entity) -> Option<f32> {
    entity
        .components
        .collider_2d()
        .filter(|shape| !shape.sensor)?;
    entity
        .components
        .character_body_2d()
        .filter(|body| body.enabled)?;
    Some(entity.components.top_down_movement()?.speed)
}

#[derive(Clone, Copy)]
struct ColliderPlacement {
    position: Vec2,
    rotation: f32,
    offset: Vec2,
    shape: Shape2d,
}

impl ColliderPlacement {
    fn from_world(world: Mat4, collider: Collider2d) -> Result<Self> {
        const TOLERANCE: f32 = 2e-5;
        let x = world.x_axis.truncate();
        let y = world.y_axis.truncate();
        let scale = Vec2::new(x.length(), y.length());
        let (axis_x, axis_y) = (x / scale.x, y / scale.y);
        ensure!(
            axis_x.z.abs() <= TOLERANCE
                && axis_y.z.abs() <= TOLERANCE
                && axis_x.dot(axis_y).abs() <= TOLERANCE,
            "use XY rotation and a transform without shear"
        );
        let rotation = axis_x.y.atan2(axis_x.x);
        let offset = world
            .transform_vector3(collider.offset.extend(0.0))
            .truncate();
        let shape = match collider.shape {
            ColliderShape2d::Box { width, height } => Shape2d::Box {
                half_extents: scale * Vec2::new(width, height) * 0.5,
            },
            ColliderShape2d::Circle { radius } => {
                ensure!(
                    (scale.x - scale.y).abs() <= scale.max_element() * TOLERANCE,
                    "keep the circle's world X and Y scale equal"
                );
                Shape2d::Ball {
                    radius: scale.x * radius,
                }
            }
        };
        Ok(Self {
            position: world.w_axis.truncate().truncate(),
            rotation,
            offset: Mat2::from_angle(-rotation) * offset,
            shape,
        })
    }
}
