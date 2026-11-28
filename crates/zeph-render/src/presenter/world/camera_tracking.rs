use std::collections::HashMap;

use anyhow::{Context, Result};
use glam::{Mat4, Quat, Vec3};
use zeph_scene::{EntityId, FIXED_HZ, Runtime};

use crate::{
    CameraFollow, CameraMotion, EditorCamera, EntityScene, Scene, SceneCamera,
    camera::{FollowSample, ObstacleBox, RigidPose, SceneObstacles, sweep_boxes},
    picking::AuthoredGeometry,
};

type WorldPose = (Mat4, Quat);

struct CameraViews {
    views: Vec<FollowView>,
    obstacles: Vec<TrackedObstacle>,
}

struct TrackedObstacle {
    entity: EntityId,
    half_extents: Vec3,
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
    blockers: Vec<usize>,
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
        Some(SceneObstacles::new(scene)?)
    } else {
        None
    };
    let obstacles = authored_obstacles
        .iter()
        .flat_map(SceneObstacles::marked)
        .map(|(name, half_extents)| {
            let entity =
                entity(name).context("Camera obstacle is missing from the runtime scene")?;
            Ok(TrackedObstacle {
                entity,
                half_extents,
                moved: false,
                bounds: runtime
                    .fixed_world_transform(entity)
                    .map(|pose| ObstacleBox::at(half_extents, pose)),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let poses = |id| runtime.fixed_rigid_transform(id);
    let mut states = Vec::new();
    for (camera, settings) in views {
        let authored = camera.base_camera(scene)?;
        let mount = camera.attached_to.as_deref().and_then(entity);
        let base = mount
            .and_then(poses)
            .and_then(|(eye, rotation)| authored.with_mount_pose(eye, rotation).ok())
            .unwrap_or(authored);
        let target = settings.follow.as_deref().and_then(entity);
        let aim = settings.look_at.as_deref().and_then(entity);
        let blockers = settings
            .collision
            .and(authored_obstacles.as_ref())
            .map_or_else(Vec::new, |marked| {
                marked.blockers(settings.follow.as_deref(), camera.attached_to.as_deref())
            });
        let sample = FollowSample::new(
            base,
            settings,
            target.and_then(poses),
            aim.and_then(poses),
            |origin, delta, radius| cast(&obstacles, &blockers, origin, delta, radius),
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
        },
        entities,
        step,
    );
    Ok(())
}

fn cast(
    obstacles: &[TrackedObstacle],
    blockers: &[usize],
    origin: Vec3,
    delta: Vec3,
    radius: f32,
) -> Option<f32> {
    sweep_boxes(
        blockers.iter().filter_map(|&index| obstacles[index].bounds),
        origin,
        delta,
        radius,
    )
}

fn step(states: &mut CameraViews, read: &mut dyn FnMut(EntityId) -> Option<WorldPose>) {
    for obstacle in &mut states.obstacles {
        let bounds = read(obstacle.entity).map(|pose| ObstacleBox::at(obstacle.half_extents, pose));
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
            |origin, delta, radius| cast(&states.obstacles, &view.blockers, origin, delta, radius),
        );
    }
}

pub(super) fn sample(
    runtime: Option<&Runtime>,
    scene: &Scene,
    view: &SceneCamera,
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
            && !state.blockers.is_empty()
            && let Some(collision) = state.settings.collision
            && let Some((target, _)) = state
                .target
                .and_then(|id| runtime.extracted_rigid_transform(id))
        {
            return collision.constrain(camera, target, |origin, delta, radius| {
                let boxes = state.blockers.iter().filter_map(|&index| {
                    let obstacle = &states.obstacles[index];
                    if obstacle.moved {
                        runtime
                            .extracted_world_transform(obstacle.entity)
                            .map(|pose| ObstacleBox::at(obstacle.half_extents, pose))
                    } else {
                        obstacle.bounds
                    }
                });
                sweep_boxes(boxes, origin, delta, radius)
            });
        }
        return Ok(camera);
    }
    view.authored_camera(scene)
}

pub(super) fn cut(runtime: Option<&Runtime>, view: &SceneCamera) -> Option<(u64, usize)> {
    let states = runtime?.fixed_pose_state::<CameraViews>()?;
    let state = states.views.iter().find(|state| state.id == view.id)?;
    Some((state.sample.cut(), 0))
}
