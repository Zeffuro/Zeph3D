use std::{fmt, num::NonZeroU64};

pub mod visual_pointer_events {
    use super::RuntimeEntity;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Phase {
        Entered,
        Exited,
    }

    impl Phase {
        pub const fn as_str(self) -> &'static str {
            match self {
                Self::Entered => "entered",
                Self::Exited => "exited",
            }
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct Event {
        pub phase: Phase,
        pub entity: Option<RuntimeEntity>,
    }
}

/// An opaque reference to one entity in the current simulation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RuntimeEntity(NonZeroU64);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WorldSelection {
    pub focused: Option<RuntimeEntity>,
    pub activated: Option<RuntimeEntity>,
}

impl RuntimeEntity {
    #[doc(hidden)]
    pub fn from_opaque(token: u64) -> Option<Self> {
        NonZeroU64::new(token).map(Self)
    }

    #[doc(hidden)]
    pub fn opaque(self) -> u64 {
        self.0.get()
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerPhase {
    Entered,
    Exited,
    Interacted,
}

impl TriggerPhase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Entered => "entered",
            Self::Exited => "exited",
            Self::Interacted => "interacted",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TriggerEvent {
    pub phase: TriggerPhase,
    pub trigger_entity: Option<RuntimeEntity>,
    pub actor: Option<RuntimeEntity>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayQuery3d {
    pub origin: [f32; 3],
    pub direction: [f32; 3],
    pub distance: f32,
    pub mask: u32,
    pub include_sensors: bool,
    pub exclude_self: bool,
}

impl RayQuery3d {
    pub const fn new(origin: [f32; 3], direction: [f32; 3], distance: f32) -> Self {
        Self {
            origin,
            direction,
            distance,
            mask: u32::MAX,
            include_sensors: false,
            exclude_self: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit3d {
    pub entity: Option<RuntimeEntity>,
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub distance: f32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RayError {
    Unavailable,
    InvalidQuery,
}

impl fmt::Display for RayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unavailable => "scene ray queries are unavailable",
            Self::InvalidQuery => "invalid 3D ray",
        })
    }
}

impl std::error::Error for RayError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpawnError {
    Unavailable,
    UnknownPrefab,
    InvalidPosition,
    Capacity,
}

impl fmt::Display for SpawnError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.message())
    }
}

impl SpawnError {
    pub const fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "prefab spawning is unavailable for this script",
            Self::UnknownPrefab => "prefab is not assigned to this script",
            Self::InvalidPosition => "prefab spawn position is outside the scene bounds",
            Self::Capacity => "scene capacity exceeded by prefab spawn",
        }
    }
}

impl std::error::Error for SpawnError {}

#[cfg(any(not(target_arch = "wasm32"), target_os = "emscripten"))]
pub mod host {
    use scoped_tls_hkt::scoped_thread_local;

    use super::{
        RayError, RayHit3d, RayQuery3d, RuntimeEntity, SpawnError, TriggerEvent, WorldSelection,
        visual_pointer_events,
    };
    use crate::properties::{PropertyKey, PropertyValue};

    pub trait QueryContext {
        fn cast_ray_3d(&self, ray: RayQuery3d) -> Result<Option<RayHit3d>, RayError>;
        fn translation(&self, entity: RuntimeEntity) -> Option<[f32; 3]>;
        fn set_outline_enabled(&self, entity: RuntimeEntity, enabled: bool) -> bool;
        fn property(&self, _entity: RuntimeEntity, _key: PropertyKey) -> Option<PropertyValue> {
            None
        }
        fn set_property(
            &self,
            _entity: RuntimeEntity,
            _key: PropertyKey,
            _value: PropertyValue,
        ) -> Result<(), &'static str> {
            Err("runtime entity property is unavailable")
        }
        fn has_component(&self, _entity: RuntimeEntity, _component: &str) -> bool {
            false
        }
        fn has_component_field(&self, entity: RuntimeEntity, component: &str, field: &str) -> bool {
            self.component_property(entity, component, field).is_some()
                || self.component_text(entity, component, field).is_some()
        }
        fn component_property(
            &self,
            _entity: RuntimeEntity,
            _component: &str,
            _field: &str,
        ) -> Option<PropertyValue> {
            None
        }
        fn component_text(
            &self,
            _entity: RuntimeEntity,
            _component: &str,
            _field: &str,
        ) -> Option<&str> {
            None
        }
        fn set_component_property(
            &self,
            _entity: RuntimeEntity,
            _component: &str,
            _field: &str,
            _value: PropertyValue,
        ) -> Result<(), &'static str> {
            Err("runtime entity property is unavailable")
        }
        fn child(&self, _entity: RuntimeEntity, _index: usize) -> Option<RuntimeEntity> {
            None
        }
        fn has_trigger_source(&self) -> bool {
            self.trigger_event_count() != 0
        }
        fn trigger_event_count(&self) -> usize {
            0
        }
        fn trigger_event(&self, _index: usize) -> Option<TriggerEvent> {
            None
        }
        fn trigger_id(&self, _index: usize) -> Option<&str> {
            None
        }
        fn has_visual_pointer_source(&self) -> bool {
            false
        }
        fn visual_pointer_event(&self, _index: usize) -> Option<visual_pointer_events::Event> {
            None
        }
        fn world_selection(&self) -> Option<WorldSelection> {
            None
        }
        fn spawn_prefab(
            &self,
            _prefab: &str,
            _position: [f32; 3],
        ) -> Result<RuntimeEntity, SpawnError> {
            Err(SpawnError::Unavailable)
        }
        fn despawn_prefab(&self, _entity: RuntimeEntity) -> bool {
            false
        }
    }

    // Both guest VMs call back synchronously without owning any scene borrows.
    scoped_thread_local!(static QUERIES: for<'a> &'a dyn QueryContext);

    pub fn with_queries<R>(queries: &dyn QueryContext, run: impl FnOnce() -> R) -> R {
        QUERIES.set(queries, run)
    }

    pub fn cast_ray_3d(ray: RayQuery3d) -> Result<Option<RayHit3d>, RayError> {
        if !QUERIES.is_set() {
            return Err(RayError::Unavailable);
        }
        QUERIES.with(|queries| queries.cast_ray_3d(ray))
    }

    pub fn translation(entity: RuntimeEntity) -> Option<[f32; 3]> {
        if !QUERIES.is_set() {
            return None;
        }
        QUERIES.with(|queries| queries.translation(entity))
    }

    pub fn set_outline_enabled(entity: RuntimeEntity, enabled: bool) -> bool {
        QUERIES.is_set() && QUERIES.with(|queries| queries.set_outline_enabled(entity, enabled))
    }

    pub fn property(entity: RuntimeEntity, key: PropertyKey) -> Option<PropertyValue> {
        if !QUERIES.is_set() {
            return None;
        }
        QUERIES.with(|queries| queries.property(entity, key))
    }

    pub fn set_property(
        entity: RuntimeEntity,
        key: PropertyKey,
        value: PropertyValue,
    ) -> Result<(), &'static str> {
        if !QUERIES.is_set() {
            return Err("runtime entity property is unavailable");
        }
        QUERIES.with(|queries| queries.set_property(entity, key, value))
    }

    pub fn has_component(entity: RuntimeEntity, component: &str) -> bool {
        QUERIES.is_set() && QUERIES.with(|queries| queries.has_component(entity, component))
    }

    pub fn has_component_field(entity: RuntimeEntity, component: &str, field: &str) -> bool {
        QUERIES.is_set()
            && QUERIES.with(|queries| queries.has_component_field(entity, component, field))
    }

    pub fn component_property(
        entity: RuntimeEntity,
        component: &str,
        field: &str,
    ) -> Option<PropertyValue> {
        if !QUERIES.is_set() {
            return None;
        }
        QUERIES.with(|queries| queries.component_property(entity, component, field))
    }

    pub fn with_component_text<R>(
        entity: RuntimeEntity,
        component: &str,
        field: &str,
        read: impl FnOnce(Option<&str>) -> R,
    ) -> R {
        if QUERIES.is_set() {
            QUERIES.with(|queries| read(queries.component_text(entity, component, field)))
        } else {
            read(None)
        }
    }

    pub fn set_component_property(
        entity: RuntimeEntity,
        component: &str,
        field: &str,
        value: PropertyValue,
    ) -> Result<(), &'static str> {
        if !QUERIES.is_set() {
            return Err("runtime entity property is unavailable");
        }
        QUERIES.with(|queries| queries.set_component_property(entity, component, field, value))
    }

    pub fn child(entity: RuntimeEntity, index: usize) -> Option<RuntimeEntity> {
        if !QUERIES.is_set() {
            return None;
        }
        QUERIES.with(|queries| queries.child(entity, index))
    }

    pub fn has_trigger_source() -> bool {
        QUERIES.is_set() && QUERIES.with(|queries| queries.has_trigger_source())
    }

    pub fn trigger_event_count() -> usize {
        if QUERIES.is_set() {
            QUERIES.with(|queries| queries.trigger_event_count())
        } else {
            0
        }
    }

    pub fn trigger_event(index: usize) -> Option<TriggerEvent> {
        if QUERIES.is_set() {
            QUERIES.with(|queries| queries.trigger_event(index))
        } else {
            None
        }
    }

    pub fn with_trigger_id<R>(index: usize, read: impl FnOnce(Option<&str>) -> R) -> R {
        if QUERIES.is_set() {
            QUERIES.with(|queries| read(queries.trigger_id(index)))
        } else {
            read(None)
        }
    }

    pub fn has_visual_pointer_source() -> bool {
        QUERIES.is_set() && QUERIES.with(|queries| queries.has_visual_pointer_source())
    }

    pub fn visual_pointer_event(index: usize) -> Option<visual_pointer_events::Event> {
        if QUERIES.is_set() {
            QUERIES.with(|queries| queries.visual_pointer_event(index))
        } else {
            None
        }
    }

    pub fn world_selection() -> Option<WorldSelection> {
        if QUERIES.is_set() {
            QUERIES.with(|queries| queries.world_selection())
        } else {
            None
        }
    }

    pub fn spawn_prefab(prefab: &str, position: [f32; 3]) -> Result<RuntimeEntity, SpawnError> {
        if !QUERIES.is_set() {
            return Err(SpawnError::Unavailable);
        }
        QUERIES.with(|queries| queries.spawn_prefab(prefab, position))
    }

    pub fn despawn_prefab(entity: RuntimeEntity) -> bool {
        QUERIES.is_set() && QUERIES.with(|queries| queries.despawn_prefab(entity))
    }
}
