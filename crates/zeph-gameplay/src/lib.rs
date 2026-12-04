mod abi;
pub mod ability;
mod catalog;
pub mod character;
pub mod duel;
#[cfg(all(feature = "reload", debug_assertions))]
mod dynamic;
pub mod lane;
mod logic;
pub mod navigation;
mod outline;
pub mod properties;
pub mod runtime_entities;
pub mod script_properties;
mod ui_widgets;
mod values;

use std::fmt;

pub use abi::*;
pub use catalog::{
    CatalogDialogue, CatalogDialogueChoice, CatalogDraft, CatalogError, CatalogItem, CatalogQuest,
    CatalogQuestStage, GameplayCatalog, MAX_CATALOG_RECORDS, MAX_DIALOGUE_CHOICES,
    MAX_QUEST_STAGES,
};
pub use logic::{INITIAL_POSITION, Logic};
pub use outline::OutlineStyle;
mod items;
pub use items::{GameplayItem, GameplayItems, MAX_GAMEPLAY_ITEMS, MAX_GAMEPLAY_ITEMS_JSON_BYTES};
pub use ui_widgets::{UiActivation, UiWidgetPatch, UiWidgetPatches, UiWidgetState, UiWidgetStates};

pub use values::{
    GAME_VARIABLE_PREFIX, GameplayNumber, GameplayNumberOperation, GameplayValue,
    GameplayValueAction, MAX_GAMEPLAY_TEXT_BYTES, qualified_game_variables, valid_gameplay_name,
    valid_gameplay_reference, valid_gameplay_text,
};

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    BadActor,
    BadTick {
        expected: u64,
        tick: u64,
    },
    TickOverflow,
    BadState,
    Abi(&'static str),
    Module {
        operation: &'static str,
        status: i32,
    },
    Load {
        operation: &'static str,
        detail: String,
    },
    BadCommand {
        index: usize,
        reason: &'static str,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadActor => write!(out, "expected a nonzero gameplay actor handle"),
            Self::BadTick { expected, tick } => {
                write!(out, "expected gameplay tick {expected}, received {tick}")
            }
            Self::TickOverflow => write!(out, "gameplay tick counter exhausted"),
            Self::BadState => write!(out, "invalid serialized gameplay state"),
            Self::Abi(reason) => write!(out, "incompatible gameplay ABI: {reason}"),
            Self::Module { operation, status } => {
                write!(
                    out,
                    "gameplay module {operation} failed with status {status}"
                )
            }
            Self::Load { operation, detail } => write!(out, "{operation}: {detail}"),
            Self::BadCommand { index, reason } => {
                write!(out, "invalid gameplay command {index}: {reason}")
            }
        }
    }
}

impl std::error::Error for Error {}

enum Backend {
    Static(Logic),
    #[cfg(all(feature = "reload", debug_assertions))]
    Dynamic(dynamic::Module),
}

pub struct Gameplay {
    backend: Backend,
    actor: u64,
    tick: u64,
    batch: [Command; MAX_COMMANDS],
}

impl Gameplay {
    pub fn new(actor: u64) -> Result<Self, Error> {
        if actor == 0 {
            return Err(Error::BadActor);
        }
        Ok(Self {
            backend: Backend::Static(Logic::new(1)),
            actor,
            tick: 0,
            batch: [Command::default(); MAX_COMMANDS],
        })
    }

    pub fn step(&mut self, tick: u64) -> Result<&[Command], Error> {
        logic::check_tick(self.tick, tick)?;
        let input = Input {
            tick,
            actor: self.actor,
        };
        let count = match &mut self.backend {
            Backend::Static(logic) => {
                self.batch[0] = logic.step(input)?;
                1
            }
            #[cfg(all(feature = "reload", debug_assertions))]
            Backend::Dynamic(module) => module.step(input, &mut self.batch)?,
        };
        self.tick = tick;
        Ok(&self.batch[..count])
    }

    pub fn snapshot(&mut self) -> Result<Vec<u8>, Error> {
        match &mut self.backend {
            Backend::Static(logic) => {
                let mut bytes = vec![0; MAX_STATE_BYTES];
                let count = logic.save(&mut bytes)?;
                bytes.truncate(count);
                Ok(bytes)
            }
            #[cfg(all(feature = "reload", debug_assertions))]
            Backend::Dynamic(module) => module.snapshot(),
        }
    }

    /// Load and probe a candidate at a fixed-step boundary, leaving the current
    /// module and state intact if the candidate is rejected.
    ///
    /// # Safety
    /// The path must name trusted native code that implements the C ABI, with
    /// no unwinding, retained host pointers, thread affinity, callbacks, or
    /// external effects from the state and probe functions.
    #[cfg(all(feature = "reload", debug_assertions))]
    pub unsafe fn reload_from(&mut self, path: &std::path::Path) -> Result<(), Error> {
        let tick = self.tick.checked_add(1).ok_or(Error::TickOverflow)?;
        let state = self.snapshot()?;
        let mut candidate = unsafe { dynamic::Module::load(path)? };
        candidate.restore(&state)?;
        let checkpoint = candidate.snapshot()?;
        let mut batch = [Command::default(); MAX_COMMANDS];
        candidate.step(
            Input {
                tick,
                actor: self.actor,
            },
            &mut batch,
        )?;
        candidate.restore(&checkpoint)?;
        if candidate.snapshot()? != checkpoint {
            return Err(Error::BadState);
        }
        self.backend = Backend::Dynamic(candidate);
        Ok(())
    }

    #[cfg(all(feature = "reload", debug_assertions))]
    pub fn loaded_path(&self) -> Option<&std::path::Path> {
        match &self.backend {
            Backend::Static(_) => None,
            Backend::Dynamic(module) => Some(module.path()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_gameplay_moves_at_fixed_ticks_and_rejects_skips() -> Result<(), Error> {
        let mut gameplay = Gameplay::new(21)?;
        assert!(gameplay.step(2).is_err());
        let mut position = INITIAL_POSITION;
        for tick in 1..=240 {
            let commands = gameplay.step(tick)?;
            assert_eq!(commands.len(), 1);
            assert_eq!(commands[0].entity, 21);
            assert_eq!(commands[0].op, MOVE);
            let current = commands[0].position;
            if tick <= 120 {
                assert!(current[0] > position[0]);
            } else {
                assert!(current[0] < position[0]);
            }
            assert_eq!(current[1..], INITIAL_POSITION[1..]);
            position = current;
        }
        assert_eq!(position, INITIAL_POSITION);
        Ok(())
    }

    #[test]
    fn restore_keeps_state_on_corruption_and_accepts_a_new_update_rate() -> Result<(), Error> {
        let mut slow = Logic::new(1);
        let mut fast = Logic::new(3);
        let input = |tick| Input { tick, actor: 8 };
        let first = slow.step(input(1))?.position[0];
        let mut snapshot = [0; 16];
        slow.save(&mut snapshot)?;
        assert!(fast.restore(&snapshot[..15]).is_err());
        fast.restore(&snapshot)?;
        let mut corrupt = snapshot;
        corrupt[4] = 255;
        assert!(fast.restore(&corrupt).is_err());
        let fast_next = fast.step(input(2))?.position[0];
        let slow_next = slow.step(input(2))?.position[0];
        assert!(fast_next > slow_next && slow_next > first);
        Ok(())
    }
}
