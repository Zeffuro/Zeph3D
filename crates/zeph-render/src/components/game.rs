use std::{collections::BTreeSet, sync::OnceLock};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Map, Value};
use zeph_gameplay::properties::{PropertyValue, references::NativeField};
#[cfg(any(feature = "luau", feature = "wasm"))]
use zeph_scene::prefab_spawn::SpawnedComponent;
use zeph_scene::{EntityId, Runtime};

mod script_fields;
pub use script_fields::GameScriptField;

use super::{
    AuthoredComponent, ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentRecord,
    DESCRIPTORS, DecodedComponent, validate_id,
};

pub trait GameComponent: Sized + Send + Sync + 'static {
    /// Schema versions in increasing order. The last entry is used for new records.
    const SCHEMAS: &'static [ComponentDescriptor];
    const SCRIPT_FIELDS: &'static [GameScriptField<Self>] = &[];

    fn from_record(record: &ComponentRecord, local_translation: [f32; 3]) -> Result<Self>;
    fn add_systems(runtime: &mut Runtime);
    fn runtime_fields(&self, local_translation: [f32; 3]) -> Map<String, Value> {
        Self::SCRIPT_FIELDS
            .iter()
            .map(|member| {
                let value = match member.read(self, local_translation) {
                    PropertyValue::Bool(v) => Value::from(v),
                    PropertyValue::Number(v) => serde_json::json!(v),
                    PropertyValue::Vector3(v) => serde_json::json!(v),
                };
                (member.descriptor.id.to_owned(), value)
            })
            .collect()
    }

    fn field_description(_field: &str) -> Option<&'static str> {
        None
    }

    fn migrate(_from: u32, _to: u32, _fields: &mut Map<String, Value>) -> Result<()> {
        Ok(())
    }
}

impl ComponentDescriptor {
    pub const fn game(
        id: &'static str,
        version: u32,
        label: &'static str,
        fields: &'static [ComponentField],
    ) -> Self {
        Self {
            id,
            version,
            label,
            fields,
            decode: |_| Ok(DecodedComponent::Game),
            migrate_from: None,
        }
    }
}

pub struct GameComponentRegistration {
    schemas: &'static [ComponentDescriptor],
    field_description: fn(&str) -> Option<&'static str>,
    validate_script_fields: fn(&ComponentDescriptor) -> Result<()>,
    script_fields: fn() -> Vec<(&'static ComponentField, NativeField)>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    bind_fields: fn(&mut Runtime) -> Result<()>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    prepare_spawn: fn(usize, &ComponentRecord, [f32; 3]) -> Result<SpawnedComponent>,
    attach: fn(&mut Runtime, EntityId, &ComponentRecord) -> Result<()>,
    add_systems: fn(&mut Runtime),
    inspect: fn(&Runtime, EntityId) -> Option<Map<String, Value>>,
    migrate: fn(u32, u32, &mut Map<String, Value>) -> Result<()>,
}

impl GameComponentRegistration {
    pub const fn of<T: GameComponent>() -> Self {
        Self {
            schemas: T::SCHEMAS,
            field_description: T::field_description,
            validate_script_fields: script_fields::validate::<T>,
            script_fields: || script_fields::descriptors::<T>().collect(),
            #[cfg(any(feature = "luau", feature = "wasm"))]
            bind_fields: Runtime::register_native_script_fields::<script_fields::Adapter<T>>,
            #[cfg(any(feature = "luau", feature = "wasm"))]
            prepare_spawn: prepare_spawn::<T>,
            attach: attach::<T>,
            add_systems: T::add_systems,
            inspect: inspect::<T>,
            migrate: T::migrate,
        }
    }
}

struct GameRegistry {
    registrations: &'static [GameComponentRegistration],
    descriptors: Box<[ComponentDescriptor]>,
}

static REGISTRY: OnceLock<GameRegistry> = OnceLock::new();

/// Register one game's compiled schemas before loading project documents.
pub fn register_game_components(registrations: &'static [GameComponentRegistration]) -> Result<()> {
    let mut ids = BTreeSet::new();
    let mut descriptors = DESCRIPTORS.to_vec();
    for registration in registrations {
        let current = registration
            .schemas
            .last()
            .context("missing game component schema")?;
        validate_id(current.id)?;
        ensure!(
            current
                .id
                .split_once('/')
                .is_some_and(|(namespace, _)| namespace != "zeph"),
            "component type {:?} uses the engine namespace",
            current.id
        );
        ensure!(
            ids.insert(current.id),
            "duplicate game component {:?}",
            current.id
        );
        let mut previous = 0;
        for schema in registration.schemas {
            ensure!(
                schema.id == current.id && schema.version > previous && !schema.label.is_empty(),
                "invalid schema sequence for game component {:?}",
                current.id
            );
            previous = schema.version;
            let mut fields = BTreeSet::new();
            for field in schema.fields {
                validate_field(field, &mut fields)?;
            }
        }
        (registration.validate_script_fields)(current)?;
        descriptors.push(*current);
    }
    let registry = GameRegistry {
        registrations,
        descriptors: descriptors.into_boxed_slice(),
    };
    match REGISTRY.get_or_init(|| registry) {
        installed if std::ptr::eq(installed.registrations, registrations) => Ok(()),
        _ => anyhow::bail!("a different game component registry is already installed"),
    }
}

fn validate_field(field: &ComponentField, fields: &mut BTreeSet<&'static str>) -> Result<()> {
    ensure!(
        !field.id.is_empty()
            && field.id.len() <= 96
            && field.id.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
            })
            && !field.label.is_empty()
            && fields.insert(field.id),
        "invalid or duplicate field {:?}",
        field.id
    );
    if let ComponentFieldKind::Number { min, max, .. } = field.kind {
        ensure!(
            min.is_finite() && max.is_finite() && min <= max,
            "invalid field range"
        );
    }
    field.decode(&serde_json::to_value(&field.default)?)?;
    Ok(())
}

pub(crate) fn script_fields(id: &str) -> Vec<(&'static ComponentField, NativeField)> {
    registration(id)
        .map(|r| (r.script_fields)())
        .unwrap_or_default()
}

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) fn bind_game_script_fields(runtime: &mut Runtime) -> Result<()> {
    if let Some(registry) = REGISTRY.get() {
        for registration in registry.registrations {
            (registration.bind_fields)(runtime)?;
        }
    }
    Ok(())
}

pub(super) fn current_descriptors() -> Option<&'static [ComponentDescriptor]> {
    Some(&REGISTRY.get()?.descriptors)
}

fn registration(id: &str) -> Option<&'static GameComponentRegistration> {
    REGISTRY
        .get()?
        .registrations
        .iter()
        .find(|registration| registration.schemas[0].id == id)
}

pub(super) fn field_description(id: &str, field: &str) -> Option<&'static str> {
    (registration(id)?.field_description)(field)
}

pub(super) fn versioned_descriptor(id: &str, version: u32) -> Option<&'static ComponentDescriptor> {
    registration(id)?
        .schemas
        .iter()
        .find(|schema| schema.version == version)
}

pub(super) fn validate_fields(
    schema: &ComponentDescriptor,
    values: &Map<String, Value>,
) -> Result<()> {
    for (id, value) in values {
        let field = schema
            .fields
            .iter()
            .find(|field| field.id == id)
            .with_context(|| format!("unknown field {id:?} on game component {:?}", schema.id))?;
        field.decode(value)?;
    }
    Ok(())
}

pub(super) fn migrate(candidate: &mut AuthoredComponent) -> Result<()> {
    let registration = registration(&candidate.id).context("game component was not registered")?;
    let mut version = candidate.version;
    for next in registration
        .schemas
        .iter()
        .filter(|schema| schema.version > candidate.version)
    {
        (registration.migrate)(version, next.version, &mut candidate.fields).with_context(
            || {
                format!(
                    "migrate {:?} version {version} to {}",
                    candidate.id, next.version
                )
            },
        )?;
        validate_fields(next, &candidate.fields)?;
        version = next.version;
    }
    Ok(())
}

fn attach<T: GameComponent>(
    runtime: &mut Runtime,
    entity: EntityId,
    record: &ComponentRecord,
) -> Result<()> {
    let local = runtime
        .local_translation(entity)
        .context("missing attached entity")?;
    runtime.insert_component(entity, T::from_record(record, local.to_array())?)
}

#[cfg(any(feature = "luau", feature = "wasm"))]
fn prepare_spawn<T: GameComponent>(
    node: usize,
    record: &ComponentRecord,
    translation: [f32; 3],
) -> Result<SpawnedComponent> {
    T::from_record(record, translation)?;
    let record = record.clone();
    Ok(SpawnedComponent::new(node, move |translation| {
        T::from_record(&record, translation)
    }))
}

fn inspect<T: GameComponent>(runtime: &Runtime, entity: EntityId) -> Option<Map<String, Value>> {
    let value = runtime.component::<T>(entity)?;
    let local = runtime.local_translation(entity)?;
    Some(value.runtime_fields(local.to_array()))
}

pub(crate) fn attach_game_component(
    runtime: &mut Runtime,
    entity: EntityId,
    record: &ComponentRecord,
    installed: &mut BTreeSet<&'static str>,
) -> Result<()> {
    let registration = registration(record.id()).context("game component was not registered")?;
    (registration.attach)(runtime, entity, record)?;
    install_systems(runtime, registration, installed);
    Ok(())
}

#[cfg(any(feature = "luau", feature = "wasm"))]
pub(crate) fn prepare_spawn_game_component(
    runtime: &mut Runtime,
    installed: &mut BTreeSet<&'static str>,
    node: usize,
    record: &ComponentRecord,
    translation: [f32; 3],
) -> Result<SpawnedComponent> {
    let registration = registration(record.id()).context("game component was not registered")?;
    let component = (registration.prepare_spawn)(node, record, translation)?;
    install_systems(runtime, registration, installed);
    Ok(component)
}

fn install_systems(
    runtime: &mut Runtime,
    registration: &GameComponentRegistration,
    installed: &mut BTreeSet<&'static str>,
) {
    if installed.insert(registration.schemas[0].id) {
        (registration.add_systems)(runtime);
    }
}

#[derive(Serialize)]
pub struct RuntimeComponentSnapshot {
    pub id: &'static str,
    pub fields: Map<String, Value>,
}

pub(crate) fn inspect_game_components(
    runtime: &Runtime,
    entity: EntityId,
) -> Vec<RuntimeComponentSnapshot> {
    REGISTRY
        .get()
        .into_iter()
        .flat_map(|registry| registry.registrations)
        .filter_map(|registration| {
            let fields = (registration.inspect)(runtime, entity)?;
            Some(RuntimeComponentSnapshot {
                id: registration.schemas[0].id,
                fields,
            })
        })
        .collect()
}
