use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_input::{Action, ActionMap, ActionName, Context};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorldSelectionSettings {
    pub next: ActionName,
    pub previous: ActionName,
    pub activate: ActionName,
}

impl WorldSelectionSettings {
    pub fn gameplay_actions(map: &ActionMap) -> impl Iterator<Item = ActionName> + '_ {
        map.named_actions.iter().copied().filter(|&name| {
            map.bindings.iter().any(|binding| {
                binding.context == Context::Gameplay && binding.action == Action::Named(name)
            })
        })
    }

    pub(crate) fn validate(&self, map: &ActionMap) -> Result<()> {
        let Self {
            next,
            previous,
            activate,
        } = *self;
        ensure!(
            next != previous && next != activate && previous != activate,
            "World Selection requires three distinct actions"
        );
        for action in [next, previous, activate] {
            ensure!(
                Self::gameplay_actions(map).any(|name| name == action),
                "World Selection needs a named Gameplay binding for {action:?}"
            );
        }
        Ok(())
    }
}
