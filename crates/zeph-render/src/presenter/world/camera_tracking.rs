use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result};
use glam::{Mat4, Quat, Vec3};
use zeph_physics::PhysicsWorld3d;
use zeph_scene::{EntityId, FIXED_HZ, Runtime};

use crate::{
    CameraFollow, CameraMotion, CollisionLayer, EditorCamera, EntityScene, Scene, SceneCamera,
    camera::{
        CameraBlockers, FollowSample, ObstacleBox, ObstacleShape, RigidPose, SceneObstacles,
        sweep_obstacles,
    },
    picking::AuthoredGeometry,
};

type WorldPose = (Mat4, Quat);

pub(in crate::presenter) enum PlayCameraHeading {
    Fixed(Quat),
    Mounted(EntityId),
    Follow(String),
}

impl PlayCameraHeading {
    pub(in crate::presenter) fn new(
        scene: &Scene,
        geometry: &AuthoredGeometry,
    ) -> Result<Option<Self>> {
        let Some(view) = scene.play_camera_view() else {
            return Ok(None);
        };
        let heading = match scene.cameras.motion(&view.id) {
            Some(CameraMotion::Follow(_)) => Self::Follow(view.id.clone()),
            Some(CameraMotion::Path(_)) => return Ok(None),
            None => {
                if let Some(anchor) = &view.attached_to {
                    let (entity, _) = geometry
                        .entities()
                        .find(|(_, id)| *id == anchor.as_str())
                        .context("Play camera mount is missing from the runtime scene")?;
                    Self::Mounted(entity)
                } else {
                    Self::Fixed(view.base_camera(scene)?.rotation())
                }
            }
        };
        Ok(Some(heading))
    }

    pub(super) fn read(&self, runtime: &Runtime) -> Result<Vec3> {
        let rotation = match self {
            Self::Fixed(rotation) => *rotation,
            Self::Mounted(entity) => {
                runtime
                    .fixed_rigid_transform(*entity)
                    .context("Missing fixed Play camera mount pose")?
                    .1
            }
            Self::Follow(id) => {
                let states = runtime
                    .fixed_pose_state::<CameraViews>()
                    .context("Missing fixed Follow camera tracking state")?;
                states
                    .views
                    .iter()
                    .find(|state| state.id == id.as_str())
                    .context("Missing fixed Play camera Follow pose")?
                    .sample
                    .fixed_rotation()
            }
        };
        let forward = (rotation * Vec3::NEG_Z).with_y(0.0);
        // A vertical view has no ground-facing forward. Use its screen-right axis.
        if forward.length_squared() <= 1e-8 {
            Ok(Vec3::Y.cross(rotation * Vec3::X).normalize())
        } else {
            Ok(forward.normalize())
        }
    }
}

struct CameraViews {
    views: Vec<FollowView>,
    obstacles: Vec<TrackedObstacle>,
    terrain: Option<Arc<PhysicsWorld3d>>,
}

struct TrackedObstacle {
    entity: EntityId,
    shape: ObstacleShape,
    bounds: Option<ObstacleBox>,
    moved: bool,
}

struct FollowView {
    id: String,
    settings: CameraFollow,
    mount: Option<EntityId>,
    target: Option<EntityId>,
    aim: Option<EntityId>,
    authored: EditorCamera,
    base: EditorCamera,
    sample: FollowSample,
    blockers: CameraBlockers,
}

impl FollowView {
    fn sample_base(&self, read: &mut dyn FnMut(EntityId) -> Option<RigidPose>) -> EditorCamera {
        self.mount
            .and_then(read)
            .and_then(|(position, rotation)| self.authored.with_mount_pose(position, rotation).ok())
            .unwrap_or(self.authored)
    }
}

pub(in crate::presenter) fn attach_camera_tracking(
    scene: &Scene,
    runtime: &mut Runtime,
    geometry: &AuthoredGeometry,
    entities: Option<&EntityScene>,
    layers: &[CollisionLayer],
) -> Result<()> {
    let views = scene.cameras.views.iter().filter_map(|camera| {
        let CameraMotion::Follow(settings) = scene.cameras.motion(&camera.id)? else {
            return None;
        };
        Some((camera, settings))
    });
    if views.clone().next().is_none() {
        return Ok(());
    }
    let ids: HashMap<_, _> = geometry.entities().map(|(id, name)| (name, id)).collect();
    let entity = |id: &str| ids.get(id).copied();
    let authored_obstacles = if views
        .clone()
        .any(|(_, settings)| settings.collision.is_some())
    {
        let scene = entities
            .or_else(|| scene.entities())
            .context("Camera collision requires an entity scene")?;
        let sources = views
            .clone()
            .filter_map(|(_, settings)| settings.collision.map(|collision| collision.source));
        Some(SceneObstacles::new(scene, layers, sources)?)
    } else {
        None
    };
    let obstacles = authored_obstacles
        .iter()
        .flat_map(SceneObstacles::boxes)
        .map(|(name, shape)| {
            let entity =
                entity(name).context("Camera obstacle is missing from the runtime scene")?;
            Ok(TrackedObstacle {
                entity,
                shape,
                moved: false,
                bounds: runtime
                    .fixed_world_transform(entity)
                    .map(|pose| shape.at(pose)),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let poses = |id| runtime.fixed_rigid_transform(id);
    let mut states = Vec::new();
    let mut terrain = None;
    for (camera, settings) in views {
        let authored = camera.base_camera(scene)?;
        let mount = camera.attached_to.as_deref().and_then(entity);
        let base = mount
            .and_then(poses)
            .and_then(|(eye, rotation)| authored.with_mount_pose(eye, rotation).ok())
            .unwrap_or(authored);
        let target = settings.follow.as_deref().and_then(entity);
        let aim = settings.look_at.as_deref().and_then(entity);
        let blockers = if let Some(obstacles) = &authored_obstacles {
            let blockers = obstacles.blockers(settings, camera.attached_to.as_deref(), layers)?;
            if blockers.terrain && terrain.is_none() {
                terrain = Some(obstacles.terrain_probe(scene)?);
            }
            blockers
        } else {
            CameraBlockers::default()
        };
        let sample = FollowSample::new(
            base,
            settings,
            target.and_then(poses),
            aim.and_then(poses),
            |origin, delta, radius| {
                cast(
                    &obstacles,
                    terrain.as_deref(),
                    &blockers,
                    origin,
                    delta,
                    radius,
                )
            },
        );
        states.push(FollowView {
            id: camera.id.clone(),
            settings: settings.clone(),
            mount,
            target,
            aim,
            authored,
            base,
            sample,
            blockers,
        });
    }
    let entities: Vec<_> = states
        .iter()
        .flat_map(|view| [view.mount, view.target, view.aim])
        .flatten()
        .chain(obstacles.iter().map(|obstacle| obstacle.entity))
        .collect();
    runtime.track_fixed_world_poses(
        "follow cameras",
        CameraViews {
            views: states,
            obstacles,
            terrain,
        },
        entities,
        step,
    );
    Ok(())
}

fn cast(
    obstacles: &[TrackedObstacle],
    terrain: Option<&PhysicsWorld3d>,
    blockers: &CameraBlockers,
    origin: Vec3,
    delta: Vec3,
    radius: f32,
) -> Option<f32> {
    sweep_obstacles(
        blockers
            .boxes
            .iter()
            .filter_map(|&index| obstacles[index].bounds),
        terrain.filter(|_| blockers.terrain),
        origin,
        delta,
        radius,
    )
}

fn step(states: &mut CameraViews, read: &mut dyn FnMut(EntityId) -> Option<WorldPose>) {
    for obstacle in &mut states.obstacles {
        let bounds = read(obstacle.entity).map(|pose| obstacle.shape.at(pose));
        obstacle.moved = bounds != obstacle.bounds;
        obstacle.bounds = bounds;
    }
    for view in &mut states.views {
        let mut rigid = |id| read(id).map(|(model, rotation)| (model.w_axis.truncate(), rotation));
        view.base = view.sample_base(&mut rigid);
        let target = view.target.and_then(&mut rigid);
        let aim = view.aim.and_then(&mut rigid);
        view.sample.step(
            view.base,
            &view.settings,
            target,
            aim,
            1.0 / FIXED_HZ as f32,
            |origin, delta, radius| {
                cast(
                    &states.obstacles,
                    states.terrain.as_deref(),
                    &view.blockers,
                    origin,
                    delta,
                    radius,
                )
            },
        );
    }
}

pub(super) fn sample(
    runtime: Option<&Runtime>,
    scene: &Scene,
    view: &SceneCamera,
    layers: &[CollisionLayer],
) -> Result<EditorCamera> {
    if let Some(runtime) = runtime
        && let Some(states) = runtime.fixed_pose_state::<CameraViews>()
        && let Some(state) = states.views.iter().find(|state| state.id == view.id)
    {
        let alpha = runtime.with_render_world(|world| {
            if world.tick() == 0 {
                1.0
            } else {
                (world.sample_seconds() * f64::from(FIXED_HZ) - (world.tick() - 1) as f64)
                    .clamp(0.0, 1.0) as f32
            }
        });
        let camera = state.sample.sampled(state.base, alpha)?;
        if alpha < 1.0
            && (state.blockers.terrain || !state.blockers.boxes.is_empty())
            && let Some(collision) = state.settings.collision
            && let Some((target, _)) = state
                .target
                .and_then(|id| runtime.extracted_rigid_transform(id))
        {
            return collision.constrain(camera, target, |origin, delta, radius| {
                let boxes = state.blockers.boxes.iter().filter_map(|&index| {
                    let obstacle = &states.obstacles[index];
                    if obstacle.moved {
                        runtime
                            .extracted_world_transform(obstacle.entity)
                            .map(|pose| obstacle.shape.at(pose))
                    } else {
                        obstacle.bounds
                    }
                });
                sweep_obstacles(
                    boxes,
                    states.terrain.as_deref().filter(|_| state.blockers.terrain),
                    origin,
                    delta,
                    radius,
                )
            });
        }
        return Ok(camera);
    }
    view.authored_camera_with_layers(scene, layers)
}

pub(super) fn cut(runtime: Option<&Runtime>, view: &SceneCamera) -> Option<(u64, usize)> {
    let states = runtime?.fixed_pose_state::<CameraViews>()?;
    let state = states.views.iter().find(|state| state.id == view.id)?;
    Some((state.sample.cut(), 0))
}
