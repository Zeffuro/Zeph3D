pub mod authoring;
mod batch;
#[cfg(test)]
mod declared_property_tests;
mod entity_properties;
#[cfg(test)]
mod entity_reference_tests;
mod entity_references;
mod gameplay;
mod gameplay_camera;
mod gameplay_catalog;
mod gameplay_items;
mod gameplay_outline;

pub use gameplay::{GameplayExtensions, GameplayInput, GameplayWrites, TriggerEvent};
pub use gameplay_camera::{CameraCommand, CameraInput};

use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use mlua::{
    Function, Lua, LuaOptions, StdLib, Table, Value, VmState,
    chunk::{ChunkMode, Compiler},
};
use zeph_gameplay::GameplayCatalog;
use zeph_gameplay::properties::ReferenceFrame;

pub const MAX_ACTORS: usize = 256;
const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MEMORY_LIMIT: usize = 4 * 1024 * 1024;
const INTERRUPT_LIMIT: u32 = 32768;
const MAX_SAFE_TICK: u64 = (1_u64 << 53) - 1;
const BUDGET_ERROR: &str = "Luau execution budget exhausted";
const GLOBALS: &[&str] = &[
    "assert", "error", "ipairs", "next", "pairs", "select", "tonumber", "tostring", "type",
    "typeof",
];
const MATH: &[&str] = &[
    "abs", "acos", "asin", "atan2", "ceil", "clamp", "cos", "floor", "max", "min", "pi", "sin",
    "sqrt", "tan",
];
const ACTOR_FIELDS: &[(&str, u8)] = &[("id", 1), ("x", 2), ("y", 3), ("z", 4)];

#[derive(Clone, Copy, Debug, Default)]
pub struct Capabilities {
    pub read_positions: bool,
    pub move_actors: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Actor {
    pub id: u32,
    pub position: [f32; 3],
    pub movable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Command {
    pub id: u32,
    pub position: [f32; 3],
}

pub use zeph_gameplay::script_properties::Value as PropertyValue;
use zeph_gameplay::script_properties::{Instance as DeclaredProperties, ValueRef};

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    InvalidSource,
    InvalidTick,
    InvalidInput,
    InvalidSpeed,
    InvalidPropertyNumber,
    InvalidBatch(&'static str),
    WriteDenied(u32),
    Vm { phase: &'static str, detail: String },
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSource => write!(out, "expected UTF-8 Luau source text up to 64 KiB"),
            Self::InvalidTick => write!(out, "gameplay tick exceeds the Luau integer range"),
            Self::InvalidInput => write!(out, "invalid or duplicate actor in Luau snapshot"),
            Self::InvalidSpeed => write!(out, "Luau speed must be finite"),
            Self::InvalidPropertyNumber => write!(out, "Luau property numbers must be finite"),
            Self::InvalidBatch(reason) => write!(out, "invalid Luau command batch: {reason}"),
            Self::WriteDenied(id) => write!(out, "Luau script cannot move actor {id}"),
            Self::Vm { phase, detail } => write!(out, "Luau {phase}: {detail}"),
        }
    }
}

impl std::error::Error for Error {}

pub struct Script {
    update: Function,
    uses_property_handles: bool,
    actor_fields: Table,
    properties: Option<Table>,
    declared_revision: Option<usize>,
    gameplay_item_snapshots: gameplay::ItemSnapshots,
    gameplay_catalog_snapshot: gameplay_catalog::CatalogSnapshot,
    lua: Lua,
    remaining: Arc<AtomicU32>,
    caps: Capabilities,
    grants: HashMap<u32, bool>,
    moved: HashSet<u32>,
    commands: Vec<Command>,
}

impl Script {
    pub fn new(name: &str, source: &str, caps: Capabilities) -> Result<Self, Error> {
        Self::new_with_properties(name, source, caps, None)
    }

    /// Supply named values as an immutable fourth argument to speed-aware updates.
    pub fn new_with_properties(
        name: &str,
        source: &str,
        caps: Capabilities,
        properties: Option<&[(String, PropertyValue)]>,
    ) -> Result<Self, Error> {
        Self::new_inner(name, source, caps, properties, None)
    }

    pub fn new_with_declared_properties(
        name: &str,
        source: &str,
        caps: Capabilities,
        declared: Option<DeclaredProperties>,
    ) -> Result<Self, Error> {
        Self::new_inner(name, source, caps, None, declared)
    }

    fn new_inner(
        name: &str,
        source: &str,
        caps: Capabilities,
        properties: Option<&[(String, PropertyValue)]>,
        declared: Option<DeclaredProperties>,
    ) -> Result<Self, Error> {
        if source.trim().is_empty() || source.len() > MAX_SOURCE_BYTES || source.contains('\0') {
            return Err(Error::InvalidSource);
        }
        let lua = Lua::new_with(StdLib::MATH, LuaOptions::default())
            .map_err(|error| vm_error("initialize", error))?;
        lua.set_memory_limit(MEMORY_LIMIT)
            .map_err(|error| vm_error("set memory limit", error))?;
        let has_declarations = declared
            .as_ref()
            .is_some_and(|instance| instance.fields().len() != 0);
        let environment = allowed_environment(&lua, declared.as_ref().filter(|_| has_declarations))
            .map_err(|error| vm_error("set globals", error))?;
        lua.sandbox(true)
            .map_err(|error| vm_error("sandbox", error))?;
        lua.set_compiler(Compiler::new().set_optimization_level(2));
        #[cfg(feature = "jit")]
        lua.enable_jit(true);

        let actor_fields =
            actor_fields(&lua).map_err(|error| vm_error("set actor fields", error))?;
        let properties = if let Some(instance) = &declared {
            Some(property_table(&lua, instance.fields())?)
        } else {
            properties
                .map(|values| {
                    property_table(
                        &lua,
                        values
                            .iter()
                            .map(|(name, value)| (name.as_str(), value.as_ref())),
                    )
                })
                .transpose()?
        };
        entity_properties::bind_declared(&lua, declared.filter(|_| has_declarations));
        let remaining = Arc::new(AtomicU32::new(INTERRUPT_LIMIT));
        let budget = remaining.clone();
        lua.set_interrupt(move |_| {
            budget
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                    value.checked_sub(1)
                })
                .map(|_| VmState::Continue)
                .map_err(|_| mlua::Error::RuntimeError(BUDGET_ERROR.into()))
        });
        let program = lua
            .load(source)
            .set_name(name)
            .set_mode(ChunkMode::Text)
            .set_environment(environment)
            .into_function()
            .map_err(|error| vm_error("compile", error))?;
        let update = program
            .call::<Function>(())
            .map_err(|error| vm_error("initialize script", error))?;
        let (uses_property_handles, declared_revision) = entity_properties::finish_binding(&lua);
        Ok(Self {
            update,
            uses_property_handles,
            actor_fields,
            properties,
            declared_revision,
            gameplay_item_snapshots: gameplay::ItemSnapshots::default(),
            gameplay_catalog_snapshot: gameplay_catalog::CatalogSnapshot::default(),
            lua,
            remaining,
            caps,
            grants: HashMap::with_capacity(MAX_ACTORS),
            moved: HashSet::with_capacity(MAX_ACTORS),
            commands: Vec::with_capacity(MAX_ACTORS),
        })
    }

    pub fn uses_entity_properties(&self) -> bool {
        self.uses_property_handles
    }

    pub fn finish_declared_properties(&mut self, commit: bool) {
        if self.declared_revision.is_some() {
            entity_properties::complete_declared(&self.lua, commit);
        }
    }

    /// Supply reference snapshots before a tick and inspect staged edits after it succeeds.
    pub fn with_entity_references<R>(&mut self, f: impl FnOnce(&mut ReferenceFrame) -> R) -> R {
        entity_properties::with_references(&self.lua, f)
    }

    pub fn step(&mut self, tick: u64, actors: &[Actor]) -> Result<&[Command], Error> {
        self.step_inner(tick, actors, None, None, GameplayExtensions::default())
            .map(|(moves, _)| moves)
    }

    pub fn step_with_speed(
        &mut self,
        tick: u64,
        actors: &[Actor],
        speed: f32,
    ) -> Result<&[Command], Error> {
        if !speed.is_finite() {
            return Err(Error::InvalidSpeed);
        }
        self.step_inner(
            tick,
            actors,
            Some(speed),
            None,
            GameplayExtensions::default(),
        )
        .map(|(moves, _)| moves)
    }

    pub fn step_with_gameplay(
        &mut self,
        tick: u64,
        actors: &[Actor],
        speed: f32,
        gameplay: GameplayInput<'_>,
    ) -> Result<(&[Command], GameplayWrites), Error> {
        self.step_with_gameplay_catalog(tick, actors, speed, gameplay, None)
    }

    pub fn step_with_gameplay_catalog(
        &mut self,
        tick: u64,
        actors: &[Actor],
        speed: f32,
        gameplay: GameplayInput<'_>,
        catalog: Option<&GameplayCatalog>,
    ) -> Result<(&[Command], GameplayWrites), Error> {
        self.step_with_gameplay_extensions(
            tick,
            actors,
            speed,
            gameplay,
            GameplayExtensions {
                catalog,
                ..GameplayExtensions::default()
            },
        )
    }

    pub fn step_with_gameplay_extensions(
        &mut self,
        tick: u64,
        actors: &[Actor],
        speed: f32,
        gameplay: GameplayInput<'_>,
        extensions: GameplayExtensions<'_>,
    ) -> Result<(&[Command], GameplayWrites), Error> {
        if !speed.is_finite() {
            return Err(Error::InvalidSpeed);
        }
        self.step_inner(tick, actors, Some(speed), Some(gameplay), extensions)
    }

    fn step_inner(
        &mut self,
        tick: u64,
        actors: &[Actor],
        speed: Option<f32>,
        gameplay: Option<GameplayInput<'_>>,
        extensions: GameplayExtensions<'_>,
    ) -> Result<(&[Command], GameplayWrites), Error> {
        if tick > MAX_SAFE_TICK {
            return Err(Error::InvalidTick);
        }
        self.grants.clear();
        if actors.len() > MAX_ACTORS {
            return Err(Error::InvalidInput);
        }
        for actor in actors {
            if actor.id == 0
                || (self.caps.read_positions && !batch::valid_position(actor.position))
                || self.grants.insert(actor.id, actor.movable).is_some()
            {
                return Err(Error::InvalidInput);
            }
        }

        self.remaining.store(INTERRUPT_LIMIT, Ordering::Relaxed);
        let input = snapshot(
            &self.lua,
            &self.actor_fields,
            actors,
            self.caps.read_positions,
        )
        .map_err(|error| vm_error("build snapshot", error))?;
        if let Some(revision) = &mut self.declared_revision {
            entity_properties::refresh_declared(
                &self.lua,
                self.properties.as_ref().expect("declared property table"),
                revision,
            )
            .map_err(|error| vm_error("refresh properties", error))?;
        }
        let uses_runtime_properties =
            self.uses_property_handles || self.declared_revision.is_some();
        if uses_runtime_properties {
            entity_properties::begin(&self.lua, extensions.entity);
        }
        let result = self.call_update(
            tick,
            input,
            speed,
            gameplay.as_ref(),
            &extensions,
            uses_runtime_properties,
        );
        if result.is_err() && uses_runtime_properties {
            entity_properties::complete_declared(&self.lua, false);
        }
        result.map(|writes| (&self.commands[..], writes))
    }

    fn call_update(
        &mut self,
        tick: u64,
        input: Table,
        speed: Option<f32>,
        gameplay: Option<&GameplayInput<'_>>,
        extensions: &GameplayExtensions<'_>,
        uses_runtime_properties: bool,
    ) -> Result<GameplayWrites, Error> {
        let (output, mut writes) = if let (Some(speed), Some(context)) = (speed, gameplay) {
            let catalog = self
                .gameplay_catalog_snapshot
                .table(&self.lua, extensions.catalog)
                .map_err(|error| vm_error("build gameplay catalog", error))?;
            let snapshot = gameplay::snapshot(
                &self.lua,
                context,
                &mut self.gameplay_item_snapshots,
                catalog,
                extensions,
            )
            .map_err(|error| vm_error("build gameplay snapshot", error))?;
            let (output, writes): (Value, Value) = self
                .update
                .call((
                    tick as f64,
                    input,
                    speed,
                    self.properties.as_ref(),
                    snapshot,
                ))
                .map_err(|error| vm_error("update", error))?;
            (output, gameplay::decode(writes, context, extensions)?)
        } else {
            let output = match (speed, &self.properties) {
                (Some(speed), Some(properties)) => {
                    self.update
                        .call::<Value>((tick as f64, input, speed, properties))
                }
                (Some(speed), None) => self.update.call::<Value>((tick as f64, input, speed)),
                (None, _) => self.update.call::<Value>((tick as f64, input)),
            }
            .map_err(|error| vm_error("update", error))?;
            (output, GameplayWrites::default())
        };
        self.commands.clear();
        self.moved.clear();
        batch::decode(
            output,
            &self.grants,
            self.caps.move_actors,
            &mut self.moved,
            &mut self.commands,
        )?;
        if uses_runtime_properties {
            writes.entity = entity_properties::finish(
                &self.lua,
                !self.commands.is_empty(),
                writes.outline.is_some(),
            )?;
        }
        Ok(writes)
    }
}

fn property_table<'a>(
    lua: &Lua,
    values: impl ExactSizeIterator<Item = (&'a str, ValueRef<'a>)>,
) -> Result<Table, Error> {
    let table = lua
        .create_table_with_capacity(0, values.len())
        .map_err(|error| vm_error("build properties", error))?;
    for (name, value) in values {
        if matches!(value, ValueRef::Number(number) if !number.is_finite())
            || matches!(value, ValueRef::Vector3(vector) if !vector.into_iter().all(f32::is_finite))
        {
            return Err(Error::InvalidPropertyNumber);
        }
        let value = entity_properties::script_value(lua, value)
            .map_err(|error| vm_error("set property", error))?;
        table
            .raw_set(name, value)
            .map_err(|error| vm_error("set property", error))?;
    }
    table.set_readonly(true);
    Ok(table)
}

fn allowed_environment(lua: &Lua, declared: Option<&DeclaredProperties>) -> mlua::Result<Table> {
    let globals = lua.globals();
    let math: Table = globals.get("math")?;
    let allowed_math = lua.create_table_with_capacity(0, MATH.len())?;
    for &name in MATH {
        allowed_math.raw_set(name, math.raw_get::<Value>(name)?)?;
    }
    allowed_math.set_readonly(true);
    let env =
        lua.create_table_with_capacity(0, GLOBALS.len() + 2 + usize::from(declared.is_some()))?;
    for &name in GLOBALS {
        env.raw_set(name, globals.get::<Value>(name)?)?;
    }
    env.raw_set("math", allowed_math)?;
    entity_properties::install(lua, &env, declared)?;
    env.set_readonly(true);
    // Builtin fast calls must respect capabilities omitted from this environment.
    env.set_safeenv(false);
    Ok(env)
}

fn actor_fields(lua: &Lua) -> mlua::Result<Table> {
    // Keep named reads out of the iteration order of existing array rows.
    let slots = lua.create_table_with_capacity(0, ACTOR_FIELDS.len())?;
    for &(name, slot) in ACTOR_FIELDS {
        slots.raw_set(name, slot)?;
    }
    slots.set_readonly(true);
    let index = lua
        .load(
            r#"
        local slots = ...
        return function(actor, field)
            local slot = slots[field]
            if slot then return actor[slot] end
        end
        "#,
        )
        .call::<Function>(slots)?;
    let fields = lua.create_table_with_capacity(0, 1)?;
    fields.raw_set("__index", index)?;
    fields.set_readonly(true);
    Ok(fields)
}

fn snapshot(
    lua: &Lua,
    actor_fields: &Table,
    actors: &[Actor],
    read_positions: bool,
) -> mlua::Result<Table> {
    let snapshot = lua.create_table_with_capacity(actors.len(), 0)?;
    for (index, actor) in actors.iter().enumerate() {
        let slots = if read_positions { 4 } else { 1 };
        let row = lua.create_table_with_capacity(slots, 0)?;
        row.raw_set(1, actor.id)?;
        if read_positions {
            for (axis, coordinate) in actor.position.into_iter().enumerate() {
                row.raw_set(axis + 2, coordinate)?;
            }
        }
        row.set_metatable(Some(actor_fields.clone()))?;
        row.set_readonly(true);
        snapshot.raw_set(index + 1, row)?;
    }
    snapshot.set_readonly(true);
    Ok(snapshot)
}

fn vm_error(phase: &'static str, error: mlua::Error) -> Error {
    let message = error.to_string();
    let mut detail = String::new();
    for character in message.chars().take(512) {
        if character.is_control() {
            detail.extend(character.escape_debug());
        } else {
            detail.push(character);
        }
    }
    Error::Vm { phase, detail }
}

#[cfg(test)]
mod tests;
