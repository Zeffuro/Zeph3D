use std::{collections::HashMap, time::Duration};

use anyhow::{Context, Result, ensure};
use glam::{Mat4, Quat, Vec3};
use zeph_ecs::{Component, World};
use zeph_schedule::{Access, FrameTiming, Phase, Resources, Schedule, SystemContext, SystemError};

mod gameplay;
pub mod physics;
mod plugin_motion;
mod scripted_motion;

pub use zeph_ecs::EntityId;
pub use zeph_schedule::FIXED_HZ;

#[derive(Clone, Copy, Debug)]
pub struct LocalTransform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for LocalTransform {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl LocalTransform {
    fn interpolated_matrix(self, next: Self, alpha: f32) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            self.scale.lerp(next.scale, alpha),
            self.rotation.slerp(next.rotation, alpha).normalize(),
            self.translation.lerp(next.translation, alpha),
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Spin {
    pub yaw: f64,
    pub pitch: f64,
    pub yaw_rate: f64,
    pub pitch_rate: f64,
}

impl Spin {
    pub fn rotation(self, tick: u64) -> Quat {
        let seconds = tick as f64 / f64::from(FIXED_HZ);
        let radians = |offset, rate| {
            let angle: f64 = offset + seconds * rate;
            angle.rem_euclid(std::f64::consts::TAU) as f32
        };
        Quat::from_rotation_y(radians(self.yaw, self.yaw_rate))
            * Quat::from_rotation_x(radians(self.pitch, self.pitch_rate))
    }
}

pub struct Pose {
    previous: LocalTransform,
    current: LocalTransform,
    offset: Quat,
}

impl Pose {
    pub fn set_fixed_translation(&mut self, translation: Vec3) -> Result<()> {
        ensure!(translation.is_finite(), "invalid fixed-step translation");
        self.previous.translation = self.current.translation;
        self.current.translation = translation;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Visual {
    Triangle,
    Quad,
    Cube,
    Sphere(u32),
    Sprite(u32),
    Collider(u32),
    Mesh(u32),
    MaterialMesh { mesh: u32, material: u32 },
    Skinned,
    SkinnedEntity(u32),
    GameplayActor,
    ScriptedActor(u8),
    PluginActor(u8),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawInstance {
    pub entity: EntityId,
    pub visual: Visual,
    pub transform: Mat4,
}

#[derive(Default)]
pub struct RenderWorld {
    instances: Vec<DrawInstance>,
    tick: u64,
    sample_seconds: f64,
}

impl RenderWorld {
    pub fn instances(&self) -> &[DrawInstance] {
        &self.instances
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn sample_seconds(&self) -> f64 {
        self.sample_seconds
    }
}

struct Node {
    entity: EntityId,
    parent: Option<usize>,
    visual: Option<Visual>,
    visual_offset: Vec3,
    global: Mat4,
    visible: bool,
    extracted_visible: bool,
}

#[derive(Default)]
struct Extraction {
    nodes: Vec<Node>,
    indices: HashMap<EntityId, usize>,
    render_world: RenderWorld,
    current_pose: bool,
}

pub struct Runtime {
    world: World,
    resources: Resources,
    schedule: Schedule,
}

impl Default for Runtime {
    fn default() -> Self {
        let mut schedule = Schedule::new();
        schedule.add_system(
            Phase::FixedUpdate,
            "spin",
            Access::new().read::<Spin>().write::<Pose>(),
            animate,
        );
        schedule.add_system(
            Phase::Extract,
            "extract world",
            Access::new().read::<Pose>().write_resource::<Extraction>(),
            extract,
        );
        let mut resources = Resources::new();
        resources.insert(Extraction::default());
        Self {
            world: World::new(),
            resources,
            schedule,
        }
    }
}

impl Runtime {
    pub fn insert_component<T: Component>(&mut self, entity: EntityId, component: T) -> Result<()> {
        ensure!(
            self.world.get::<T>(entity).is_err(),
            "entity already has this component type"
        );
        Ok(self.world.insert(entity, component)?)
    }

    pub fn component<T: Component>(
        &self,
        entity: EntityId,
    ) -> Option<impl std::ops::Deref<Target = T> + '_> {
        self.world.get::<T>(entity).ok()
    }

    pub fn add_fixed_system(
        &mut self,
        name: &'static str,
        access: Access,
        run: impl Fn(&mut SystemContext<'_>) -> Result<(), SystemError> + Send + Sync + 'static,
    ) {
        self.schedule
            .add_system(Phase::FixedUpdate, name, access, run);
    }

    pub fn spawn(
        &mut self,
        parent: Option<EntityId>,
        mut local: LocalTransform,
        spin: Option<Spin>,
        visual: Option<Visual>,
    ) -> Result<EntityId> {
        ensure!(
            local.scale.is_finite()
                && local.translation.is_finite()
                && local.rotation.is_normalized(),
            "invalid local transform"
        );
        let mut extraction = self
            .resources
            .get_mut::<Extraction>()
            .expect("extraction resource");
        let parent = parent
            .map(|id| {
                extraction
                    .indices
                    .get(&id)
                    .copied()
                    .context("parent is outside this scene")
            })
            .transpose()?;
        let offset = local.rotation;
        if let Some(spin) = spin {
            ensure!(
                [spin.yaw, spin.pitch, spin.yaw_rate, spin.pitch_rate]
                    .into_iter()
                    .all(|value| value.is_finite() && value.abs() <= f64::from(f32::MAX)),
                "invalid spin"
            );
            local.rotation = (offset * spin.rotation(0)).normalize();
        }
        let pose = Pose {
            previous: local,
            current: local,
            offset,
        };
        let entity = match spin {
            Some(spin) => self.world.spawn((pose, spin)),
            None => self.world.spawn((pose,)),
        };
        let index = extraction.nodes.len();
        extraction.indices.insert(entity, index);
        extraction.nodes.push(Node {
            entity,
            parent,
            visual,
            visual_offset: Vec3::ZERO,
            global: Mat4::IDENTITY,
            visible: true,
            extracted_visible: false,
        });
        Ok(entity)
    }

    pub fn advance(&mut self, elapsed: Duration) -> Result<FrameTiming> {
        self.advance_sampled(elapsed, false)
    }

    pub fn local_translation(&self, entity: EntityId) -> Option<Vec3> {
        Some(self.world.get::<Pose>(entity).ok()?.current.translation)
    }

    pub fn publish_translation(&mut self, entity: EntityId, translation: Vec3) -> Result<()> {
        ensure!(translation.is_finite(), "invalid external translation");
        let mut pose = self.world.get_mut::<Pose>(entity)?;
        pose.current.translation = translation;
        pose.previous.translation = translation;
        Ok(())
    }

    pub fn publish_rigid_pose(
        &mut self,
        entity: EntityId,
        translation: Vec3,
        rotation: Quat,
    ) -> Result<()> {
        ensure!(
            translation.is_finite() && rotation.is_finite() && rotation.is_normalized(),
            "invalid external rigid pose"
        );
        let mut pose = self.world.get_mut::<Pose>(entity)?;
        pose.current.translation = translation;
        pose.current.rotation = rotation;
        pose.previous.translation = translation;
        pose.previous.rotation = rotation;
        Ok(())
    }

    pub fn set_visual_offset(&mut self, entity: EntityId, offset: Vec3) -> Result<()> {
        ensure!(offset.is_finite(), "invalid visual offset");
        let mut extraction = self
            .resources
            .get_mut::<Extraction>()
            .expect("extraction resource");
        let index = *extraction
            .indices
            .get(&entity)
            .context("visual offset entity is outside this scene")?;
        extraction.nodes[index].visual_offset = offset;
        Ok(())
    }

    /// Hide or restore a subtree at extraction, preserving each descendant's visibility choice.
    pub fn set_subtree_visible(&mut self, entity: EntityId, visible: bool) -> Result<()> {
        let mut extraction = self
            .resources
            .get_mut::<Extraction>()
            .expect("extraction resource");
        let index = *extraction
            .indices
            .get(&entity)
            .context("visibility entity is outside this scene")?;
        extraction.nodes[index].visible = visible;
        Ok(())
    }

    pub fn advance_current_pose(&mut self, elapsed: Duration) -> Result<FrameTiming> {
        self.advance_sampled(elapsed, true)
    }

    fn advance_sampled(&mut self, elapsed: Duration, current_pose: bool) -> Result<FrameTiming> {
        self.clear_frame_contacts();
        self.resources
            .get_mut::<Extraction>()
            .expect("extraction resource")
            .current_pose = current_pose;
        Ok(self
            .schedule
            .advance(elapsed, &mut self.world, &mut self.resources)?)
    }

    pub fn with_render_world<T>(&self, read: impl FnOnce(&RenderWorld) -> T) -> T {
        let extraction = self
            .resources
            .get::<Extraction>()
            .expect("extraction resource");
        read(&extraction.render_world)
    }

    pub fn extracted_transform(&self, entity: EntityId) -> Option<Mat4> {
        let extraction = self
            .resources
            .get::<Extraction>()
            .expect("extraction resource");
        let node = &extraction.nodes[*extraction.indices.get(&entity)?];
        node.extracted_visible.then_some(node.global)
    }
}

fn animate(context: &mut SystemContext<'_>) -> Result<(), SystemError> {
    let tick = context.time().tick;
    context
        .components
        .for_each_read_write::<Spin, Pose>(|_, spin, pose| {
            pose.previous = pose.current;
            pose.current.rotation = (pose.offset * spin.rotation(tick)).normalize();
        })
}

fn extract(context: &mut SystemContext<'_>) -> Result<(), SystemError> {
    let time = context.time();
    let mut resource = context.resources.get_mut::<Extraction>()?;
    let Extraction {
        nodes,
        render_world,
        current_pose,
        ..
    } = &mut *resource;
    let alpha = if *current_pose {
        1.0
    } else {
        time.interpolation_alpha as f32
    };
    render_world.instances.clear();
    render_world.tick = time.tick;
    render_world.sample_seconds = if time.tick == 0 {
        0.0
    } else {
        (time.tick.saturating_sub(1) as f64 + f64::from(alpha)) / f64::from(FIXED_HZ)
    };
    for index in 0..nodes.len() {
        let (parent_global, parent_visible) = nodes[index]
            .parent
            .map_or((Mat4::IDENTITY, true), |parent| {
                (nodes[parent].global, nodes[parent].extracted_visible)
            });
        let node = &mut nodes[index];
        node.extracted_visible = node.visible && parent_visible;
        if !node.extracted_visible {
            continue;
        }
        let pose = context.components.get::<Pose>(node.entity)?;
        node.global = parent_global * pose.previous.interpolated_matrix(pose.current, alpha);
        if let Some(visual) = node.visual {
            let transform = if node.visual_offset == Vec3::ZERO {
                node.global
            } else {
                node.global * Mat4::from_translation(node.visual_offset)
            };
            render_world.instances.push(DrawInstance {
                entity: node.entity,
                transform,
                visual,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        cell::Cell,
    };

    use super::*;

    thread_local! {
        static ALLOCATIONS: Cell<Option<u32>> = const { Cell::new(None) };
    }

    struct AllocationTracker;

    #[global_allocator]
    static ALLOCATOR: AllocationTracker = AllocationTracker;

    unsafe impl GlobalAlloc for AllocationTracker {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            record_allocation();
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
            unsafe { System.dealloc(pointer, layout) };
        }

        unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            record_allocation();
            unsafe { System.realloc(pointer, layout, size) }
        }
    }

    fn record_allocation() {
        let _ = ALLOCATIONS.try_with(|count| {
            if let Some(value) = count.get() {
                count.set(Some(value + 1));
            }
        });
    }

    #[test]
    fn transforms_extract_in_parent_order_and_reuse_snapshot_storage() -> Result<()> {
        let mut runtime = Runtime::default();
        let parent = runtime.spawn(
            None,
            LocalTransform {
                translation: Vec3::Y,
                ..Default::default()
            },
            Some(Spin {
                yaw: 0.0,
                pitch: 0.0,
                yaw_rate: 1.0,
                pitch_rate: 0.0,
            }),
            None,
        )?;
        let child = runtime.spawn(
            Some(parent),
            LocalTransform {
                translation: Vec3::X,
                ..Default::default()
            },
            None,
            Some(Visual::Cube),
        )?;
        runtime.advance(Duration::ZERO)?;
        let start = runtime.with_render_world(|world| {
            assert_eq!(world.instances().len(), 1);
            assert_eq!(world.instances()[0].entity, child);
            assert_eq!(
                world.instances()[0].transform.transform_point3(Vec3::ZERO),
                Vec3::X + Vec3::Y
            );
            world.instances().as_ptr()
        });
        let first = runtime.advance(Duration::from_millis(25))?;
        assert_eq!(first.fixed_steps, 1);
        runtime.with_render_world(|world| {
            assert_eq!(world.tick(), 1);
            assert_eq!(world.instances().as_ptr(), start);
            let position = world.instances()[0].transform.transform_point3(Vec3::ZERO);
            assert!(position.z < 0.0);
            assert_eq!(position.y, 1.0);
        });
        let mut other = Runtime::default();
        assert!(
            other
                .spawn(Some(parent), LocalTransform::default(), None, None)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn subtree_visibility_preserves_child_choices_and_updates_restored_transforms() -> Result<()> {
        let mut runtime = Runtime::default();
        let root = runtime.spawn(None, LocalTransform::default(), None, None)?;
        let branch = runtime.spawn(
            Some(root),
            LocalTransform::default(),
            None,
            Some(Visual::Cube),
        )?;
        let leaf = runtime.spawn(
            Some(branch),
            LocalTransform::default(),
            None,
            Some(Visual::Cube),
        )?;
        let other = runtime.spawn(None, LocalTransform::default(), None, Some(Visual::Cube))?;

        runtime.set_subtree_visible(leaf, false)?;
        runtime.set_subtree_visible(root, false)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.with_render_world(|world| {
            assert_eq!(world.instances().len(), 1);
            assert_eq!(world.instances()[0].entity, other);
        });

        runtime.publish_translation(root, Vec3::X)?;
        runtime.publish_translation(branch, Vec3::Y)?;
        runtime.set_subtree_visible(root, true)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.with_render_world(|world| {
            assert_eq!(world.instances().len(), 2);
            let restored = &world.instances()[0];
            assert_eq!(restored.entity, branch);
            assert_eq!(
                restored.transform.transform_point3(Vec3::ZERO),
                Vec3::X + Vec3::Y
            );
            assert_eq!(world.instances()[1].entity, other);
        });

        let mut unrelated = Runtime::default();
        assert!(unrelated.set_subtree_visible(root, false).is_err());
        Ok(())
    }

    #[test]
    fn warmed_fixed_update_and_extraction_do_not_allocate() -> Result<()> {
        let mut runtime = Runtime::default();
        let spin = Spin {
            yaw: 0.1,
            pitch: 0.3,
            yaw_rate: 1.0,
            pitch_rate: -0.5,
        };
        let parent = runtime.spawn(None, LocalTransform::default(), Some(spin), None)?;
        for index in 0..128 {
            runtime.spawn(
                Some(parent),
                LocalTransform {
                    translation: Vec3::splat(index as f32),
                    ..Default::default()
                },
                Some(spin),
                Some(Visual::Cube),
            )?;
        }
        let step = Duration::from_nanos(16_666_667);
        for _ in 0..4 {
            runtime.advance(step)?;
        }
        ALLOCATIONS.set(Some(0));
        let result = (0..120).try_for_each(|_| runtime.advance(step).map(|_| ()));
        let allocations = ALLOCATIONS.replace(None);
        result?;
        assert_eq!(allocations, Some(0));
        assert_eq!(
            runtime.with_render_world(|world| world.instances().len()),
            128
        );
        Ok(())
    }
}
