use std::{collections::BTreeSet, sync::OnceLock};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Map, Value};
use zeph_scene::{EntityId, Runtime};

use super::{
    AuthoredComponent, ComponentDescriptor, ComponentField, ComponentFieldKind, ComponentRecord,
    DESCRIPTORS, DecodedComponent, validate_id,
};

pub trait GameComponent: Sized + Send + Sync + 'static {
    /// Schema versions in increasing order. The last entry is used for new records.
    const SCHEMAS: &'static [ComponentDescriptor];

    fn from_record(record: &ComponentRecord, local_translation: [f32; 3]) -> Result<Self>;
    fn add_systems(runtime: &mut Runtime);
    fn runtime_fields(&self, local_translation: [f32; 3]) -> Map<String, Value>;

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
    attach: fn(&mut Runtime, EntityId, &ComponentRecord) -> Result<()>,
    add_systems: fn(&mut Runtime),
    inspect: fn(&Runtime, EntityId) -> Option<Map<String, Value>>,
    migrate: fn(u32, u32, &mut Map<String, Value>) -> Result<()>,
}

impl GameComponentRegistration {
    pub const fn of<T: GameComponent>() -> Self {
        Self {
            schemas: T::SCHEMAS,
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
                ensure!(
                    !field.id.is_empty()
                        && field.id.len() <= 96
                        && field.id.bytes().all(|byte| {
                            byte.is_ascii_lowercase()
                                || byte.is_ascii_digit()
                                || matches!(byte, b'-' | b'_')
                        })
                        && !field.label.is_empty()
                        && fields.insert(field.id),
                    "invalid or duplicate field {:?} on game component {:?}",
                    field.id,
                    schema.id
                );
                if let ComponentFieldKind::Number { min, max, .. } = field.kind {
                    ensure!(
                        min.is_finite() && max.is_finite() && min <= max,
                        "invalid field range"
                    );
                }
                field.decode(&serde_json::to_value(&field.default)?)?;
            }
        }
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
    if installed.insert(registration.schemas[0].id) {
        (registration.add_systems)(runtime);
    }
    Ok(())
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
