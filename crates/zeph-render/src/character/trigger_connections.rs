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

pub(crate) struct Connections(HashMap<String, Vec<Connection>>);

struct Connection {
    authored: TriggerConnection,
    fired: bool,
}

impl Connections {
    pub(crate) fn new<'a>(
        authored: impl IntoIterator<Item = (&'a str, &'a [TriggerConnection])>,
    ) -> Self {
        Self(
            authored
                .into_iter()
                .filter(|(_, connections)| !connections.is_empty())
                .map(|(entity, connections)| {
                    let connections = connections
                        .iter()
                        .cloned()
                        .map(|authored| Connection {
                            authored,
                            fired: false,
                        })
                        .collect();
                    (entity.to_owned(), connections)
                })
                .collect(),
        )
    }

    pub(crate) fn dispatch<'a>(
        &mut self,
        events: impl IntoIterator<Item = (&'a str, CharacterTriggerPhase)>,
        runtime: &mut Runtime,
    ) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        for (trigger, phase) in events {
            let Some(connections) = self.0.get_mut(trigger) else {
                continue;
            };
            for connection in connections {
                let authored = &connection.authored;
                if !connection.fired && authored.event == phase {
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
