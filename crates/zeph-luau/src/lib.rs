mod batch;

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

pub const MAX_ACTORS: usize = 256;
const MAX_SOURCE_BYTES: usize = 64 * 1024;
const MEMORY_LIMIT: usize = 4 * 1024 * 1024;
const INTERRUPT_LIMIT: u32 = 32768;
const MAX_SAFE_TICK: u64 = (1_u64 << 53) - 1;
const BUDGET_ERROR: &str = "Luau execution budget exhausted";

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

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    InvalidSource,
    InvalidTick,
    InvalidInput,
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
            Self::InvalidBatch(reason) => write!(out, "invalid Luau command batch: {reason}"),
            Self::WriteDenied(id) => write!(out, "Luau script cannot move actor {id}"),
            Self::Vm { phase, detail } => write!(out, "Luau {phase}: {detail}"),
        }
    }
}

impl std::error::Error for Error {}

pub struct Script {
    update: Function,
    lua: Lua,
    remaining: Arc<AtomicU32>,
    caps: Capabilities,
    grants: HashMap<u32, bool>,
    moved: HashSet<u32>,
    commands: Vec<Command>,
}

impl Script {
    pub fn new(name: &str, source: &str, caps: Capabilities) -> Result<Self, Error> {
        if source.trim().is_empty() || source.len() > MAX_SOURCE_BYTES || source.contains('\0') {
            return Err(Error::InvalidSource);
        }
        let lua = Lua::new_with(StdLib::MATH, LuaOptions::default())
            .map_err(|error| vm_error("initialize", error))?;
        lua.set_memory_limit(MEMORY_LIMIT)
            .map_err(|error| vm_error("set memory limit", error))?;
        let environment =
            allowed_environment(&lua).map_err(|error| vm_error("set globals", error))?;
        lua.sandbox(true)
            .map_err(|error| vm_error("sandbox", error))?;
        lua.set_compiler(Compiler::new().set_optimization_level(2));
        #[cfg(feature = "jit")]
        lua.enable_jit(true);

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
        Ok(Self {
            update,
            lua,
            remaining,
            caps,
            grants: HashMap::with_capacity(MAX_ACTORS),
            moved: HashSet::with_capacity(MAX_ACTORS),
            commands: Vec::with_capacity(MAX_ACTORS),
        })
    }

    pub fn step(&mut self, tick: u64, actors: &[Actor]) -> Result<&[Command], Error> {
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
        let input = snapshot(&self.lua, actors, self.caps.read_positions)
            .map_err(|error| vm_error("build snapshot", error))?;
        let output = self
            .update
            .call::<Value>((tick as f64, input))
            .map_err(|error| vm_error("update", error))?;
        self.commands.clear();
        self.moved.clear();
        batch::decode(
            output,
            &self.grants,
            self.caps.move_actors,
            &mut self.moved,
            &mut self.commands,
        )?;
        Ok(&self.commands)
    }
}

fn allowed_environment(lua: &Lua) -> mlua::Result<Table> {
    let globals = lua.globals();
    let math: Table = globals.get("math")?;
    let allowed_math = lua.create_table_with_capacity(0, 14)?;
    for name in [
        "abs", "acos", "asin", "atan2", "ceil", "clamp", "cos", "floor", "max", "min", "pi", "sin",
        "sqrt", "tan",
    ] {
        allowed_math.raw_set(name, math.raw_get::<Value>(name)?)?;
    }
    allowed_math.set_readonly(true);
    let env = lua.create_table_with_capacity(0, 11)?;
    for name in [
        "assert", "error", "ipairs", "next", "pairs", "select", "tonumber", "tostring", "type",
        "typeof",
    ] {
        env.raw_set(name, globals.get::<Value>(name)?)?;
    }
    env.raw_set("math", allowed_math)?;
    env.set_readonly(true);
    // Builtin fast calls must respect capabilities omitted from this environment.
    env.set_safeenv(false);
    Ok(env)
}

fn snapshot(lua: &Lua, actors: &[Actor], read_positions: bool) -> mlua::Result<Table> {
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
