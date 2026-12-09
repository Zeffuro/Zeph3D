use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_gameplay::{GameplayValue, GameplayValueAction};
use zeph_scene::Runtime;

use super::CharacterTriggerPhase;

pub const MAX_TRIGGER_CONNECTIONS: usize = 32;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerConnection {
    pub event: CharacterTriggerPhase,
    pub variable: String,
    pub action: GameplayValueAction,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub character_2d_only: bool,
}

pub fn validate_trigger_connections(
    connections: &[TriggerConnection],
    values: &BTreeMap<String, GameplayValue>,
) -> Result<()> {
    ensure!(
        connections.len() <= MAX_TRIGGER_CONNECTIONS,
        "a trigger supports up to {MAX_TRIGGER_CONNECTIONS} connections"
    );
    let mut destinations = HashSet::new();
    for connection in connections {
        let variable = &connection.variable;
        let value = values
            .get(variable)
            .with_context(|| format!("unknown gameplay variable {variable:?}"))?;
        ensure!(
            connection.action.valid_for(value),
            "connection action for {variable:?} needs a valid {} value",
            value.type_label()
        );
        ensure!(
            destinations.insert((connection.event, variable)),
            "there is already a {:?} connection to {variable:?}",
            connection.event
        );
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Connections {
    by_trigger: HashMap<String, Vec<Connection>>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    retiring: Vec<Box<str>>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    expired: Vec<Box<str>>,
}

struct Connection {
    authored: TriggerConnection,
    fired: bool,
}

impl Connections {
    pub(crate) fn new<'a>(
        authored: impl IntoIterator<Item = (&'a str, &'a [TriggerConnection])>,
    ) -> Self {
        let mut connections = Self::default();
        for (entity, entries) in authored {
            connections.insert(entity, entries);
        }
        connections
    }

    pub(crate) fn insert(&mut self, trigger: impl Into<String>, connections: &[TriggerConnection]) {
        if connections.is_empty() {
            return;
        }
        let entries = connections
            .iter()
            .cloned()
            .map(|authored| Connection {
                authored,
                fired: false,
            })
            .collect();
        self.by_trigger.insert(trigger.into(), entries);
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn retire(&mut self, trigger: &str) {
        if self.by_trigger.contains_key(trigger) {
            self.retiring.push(trigger.into());
        }
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn begin_step(&mut self) {
        for trigger in self.expired.drain(..) {
            self.by_trigger.remove(trigger.as_ref());
        }
        // All motor and rigid exits can still dispatch during the first step after removal.
        std::mem::swap(&mut self.retiring, &mut self.expired);
    }

    pub(crate) fn dispatch<'a>(
        &mut self,
        events: impl IntoIterator<Item = (&'a str, CharacterTriggerPhase)>,
        runtime: &mut Runtime,
    ) -> Result<()> {
        self.dispatch_with_2d_characters(
            events
                .into_iter()
                .map(|(trigger, phase)| (trigger, phase, false)),
            runtime,
        )
    }

    pub(crate) fn dispatch_with_2d_characters<'a>(
        &mut self,
        events: impl IntoIterator<Item = (&'a str, CharacterTriggerPhase, bool)>,
        runtime: &mut Runtime,
    ) -> Result<()> {
        if self.by_trigger.is_empty() {
            return Ok(());
        }
        for (trigger, phase, character_2d) in events {
            let Some(connections) = self.by_trigger.get_mut(trigger) else {
                continue;
            };
            for connection in connections {
                let authored = &connection.authored;
                if !connection.fired
                    && authored.event == phase
                    && (!authored.character_2d_only || character_2d)
                {
                    runtime
                        .apply_gameplay_action(&authored.variable, &authored.action)
                        .with_context(|| format!("trigger {trigger:?} {phase:?}"))?;
                    connection.fired = authored.once;
                }
            }
        }
        Ok(())
    }
}
