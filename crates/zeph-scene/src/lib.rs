use std::{collections::HashMap, time::Duration};

use anyhow::{Context, Result, ensure};
use glam::{Mat4, Quat, Vec3};
use zeph_ecs::{Component, World};
use zeph_schedule::{Access, FrameTiming, Phase, Resources, Schedule, SystemContext, SystemError};

#[cfg(feature = "luau")]
mod entity_luau;
#[cfg(any(feature = "luau", feature = "wasm"))]
mod entity_references;
#[cfg(any(feature = "luau", feature = "wasm"))]
mod native_properties;
#[cfg(any(feature = "luau", feature = "wasm"))]
pub use native_properties::NativeScriptFields;
#[cfg(feature = "wasm")]
mod entity_wasm;
mod gameplay;
pub mod physics;
mod plugin_motion;
mod pose_tracking;
#[cfg(feature = "luau")]
mod script_camera;
#[cfg(any(feature = "luau", feature = "wasm"))]
mod script_properties;
mod script_state;
mod scripted_motion;
mod static_transforms;

#[cfg(feature = "wasm")]
pub use entity_wasm::{EntityWasmModule, validate_entity_wasm};
#[cfg(feature = "luau")]
pub use script_camera::CameraRequest;
pub use script_state::{FixedGameplayEffects, validate_gameplay_values};
pub use static_transforms::StaticTransformEdit;
pub use zeph_ecs::EntityId;
#[cfg(feature = "luau")]
pub use zeph_luau::PropertyValue as LuauPropertyValue;
pub use zeph_schedule::FIXED_HZ;
#[cfg(feature = "wasm")]
pub use zeph_wasm::PropertyValue as WasmPropertyValue;

pub const MAX_ENTITY_SCRIPTS: usize = 16;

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
    fn interpolated_rotation(self, next: Self, alpha: f32) -> Quat {
        self.rotation.slerp(next.rotation, alpha).normalize()
    }

    fn interpolated_matrix(self, next: Self, alpha: f32) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            self.scale.lerp(next.scale, alpha),
            self.interpolated_rotation(next, alpha),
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
    #[cfg(any(feature = "luau", feature = "wasm"))]
    has_spin: bool,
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

impl Node {
    fn visual_transform(&self, global: Mat4) -> Mat4 {
        if self.visual_offset == Vec3::ZERO {
            global
        } else {
            global * Mat4::from_translation(self.visual_offset)
        }
    }
}

#[derive(Default)]
struct Extraction {
    nodes: Vec<Node>,
    indices: HashMap<EntityId, usize>,
    render_world: RenderWorld,
    current_pose: bool,
    sampled_alpha: Option<f32>,
}

impl Extraction {
    fn set_subtree_visible(&mut self, entity: EntityId, visible: bool) -> Result<()> {
        let index = *self
            .indices
            .get(&entity)
            .context("visibility entity is outside this scene")?;
        self.nodes[index].visible = visible;
        Ok(())
    }
}

pub struct Runtime {
    #[cfg(any(feature = "luau", feature = "wasm"))]
    property_topology: script_properties::TopologyState,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    native_properties: native_properties::NativeProperties,
    world: World,
    resources: Resources,
    schedule: Schedule,
    #[cfg(feature = "luau")]
    entity_luau: entity_luau::EntityLuau,
    #[cfg(feature = "wasm")]
    entity_wasm: entity_wasm::EntityWasm,
    fixed_started: bool,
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
            #[cfg(any(feature = "luau", feature = "wasm"))]
            property_topology: Default::default(),
            #[cfg(any(feature = "luau", feature = "wasm"))]
            native_properties: Default::default(),
            resources,
            schedule,
            #[cfg(feature = "luau")]
            entity_luau: entity_luau::EntityLuau::default(),
            #[cfg(feature = "wasm")]
            entity_wasm: entity_wasm::EntityWasm::default(),
            fixed_started: false,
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
            #[cfg(any(feature = "luau", feature = "wasm"))]
            has_spin: spin.is_some(),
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
        #[cfg(any(feature = "luau", feature = "wasm"))]
        self.property_topology.node_added();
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
        self.resources
            .get_mut::<Extraction>()
            .expect("extraction resource")
            .set_subtree_visible(entity, visible)
    }

    pub fn advance_current_pose(&mut self, elapsed: Duration) -> Result<FrameTiming> {
        self.advance_sampled(elapsed, true)
    }

    fn advance_sampled(&mut self, elapsed: Duration, current_pose: bool) -> Result<FrameTiming> {
        #[cfg(any(feature = "luau", feature = "wasm"))]
        self.refresh_property_hierarchy();
        self.clear_frame_contacts();
        self.resources
            .get_mut::<Extraction>()
            .expect("extraction resource")
            .current_pose = current_pose;
        let result = self
            .schedule
            .advance(elapsed, &mut self.world, &mut self.resources);
        self.fixed_started |= result.as_ref().map_or(true, |timing| timing.time.tick > 0);
        Ok(result?)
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

    pub fn extracted_visual_position(&self, entity: EntityId) -> Option<Vec3> {
        self.extracted_visual_transform(entity)
            .map(|transform| transform.w_axis.truncate())
    }

    pub fn extracted_visual_transform(&self, entity: EntityId) -> Option<Mat4> {
        let extraction = self.resources.get::<Extraction>()?;
        let node = &extraction.nodes[*extraction.indices.get(&entity)?];
        (node.extracted_visible && node.visual.is_some())
            .then(|| node.visual_transform(node.global))
    }

    /// Rotation in the authored local basis at the current extraction sample.
    pub fn extracted_local_rotation_delta(&self, entity: EntityId) -> Option<Quat> {
        let alpha = self.resources.get::<Extraction>()?.sampled_alpha?;
        let pose = self.world.get::<Pose>(entity).ok()?;
        if pose.previous.rotation == pose.offset && pose.current.rotation == pose.offset {
            return Some(Quat::IDENTITY);
        }
        let sampled = pose.previous.interpolated_rotation(pose.current, alpha);
        Some(pose.offset.conjugate() * sampled)
    }

    /// Sample position with the full parent transform and orientation without inherited scale.
    pub fn extracted_rigid_transform(&self, entity: EntityId) -> Option<(Vec3, Quat)> {
        let (transform, rotation) = self.extracted_world_transform(entity)?;
        Some((transform.w_axis.truncate(), rotation))
    }

    pub fn extracted_world_transform(&self, entity: EntityId) -> Option<(Mat4, Quat)> {
        let extraction = self.resources.get::<Extraction>()?;
        let alpha = extraction.sampled_alpha?;
        let index = *extraction.indices.get(&entity)?;
        let node = &extraction.nodes[index];
        let mut next = Some(index);
        let mut rotation = Quat::IDENTITY;
        let mut hidden_transform = Mat4::IDENTITY;
        while let Some(index) = next {
            let ancestor = &extraction.nodes[index];
            let pose = self.world.get::<Pose>(ancestor.entity).ok()?;
            rotation = pose.previous.interpolated_rotation(pose.current, alpha) * rotation;
            if !node.extracted_visible {
                hidden_transform =
                    pose.previous.interpolated_matrix(pose.current, alpha) * hidden_transform;
            }
            next = ancestor.parent;
        }
        let transform = if node.extracted_visible {
            node.global
        } else {
            hidden_transform
        };
        Some((transform, rotation.normalize()))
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
        sampled_alpha,
        ..
    } = &mut *resource;
    let alpha = if *current_pose {
        1.0
    } else {
        time.interpolation_alpha as f32
    };
    *sampled_alpha = Some(alpha);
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
            render_world.instances.push(DrawInstance {
                entity: node.entity,
                transform: node.visual_transform(node.global),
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
