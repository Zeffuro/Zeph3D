use zeph_input::{Action, PlayerActions};
use zeph_scene::{EntityId, Runtime};

use super::SceneRenderer;
use crate::{WorldSelectionSettings, behavior_machine_runtime::BehaviorMachines};

type SelectionKey = (i32, EntityId);

pub(super) struct WorldSelection {
    settings: WorldSelectionSettings,
    cursor: Option<SelectionKey>,
}

impl WorldSelection {
    pub(super) fn new(settings: WorldSelectionSettings) -> Self {
        Self {
            settings,
            cursor: None,
        }
    }

    fn sample(
        &mut self,
        runtime: &Runtime,
        actions: &PlayerActions,
    ) -> (Option<EntityId>, Option<EntityId>) {
        let next = actions.pressed(Action::Named(self.settings.next));
        let previous = actions.pressed(Action::Named(self.settings.previous));
        if next != previous {
            self.cursor = runtime
                .with_visible_world_selectables(|targets| navigate(targets, self.cursor, next));
        }
        let focused = self
            .cursor
            .map(|(_, id)| id)
            .filter(|&id| runtime.is_world_selectable_visible(id));
        let activated = if actions.pressed(Action::Named(self.settings.activate)) {
            focused
        } else {
            None
        };
        (focused, activated)
    }
}

fn navigate(
    targets: &mut dyn Iterator<Item = SelectionKey>,
    cursor: Option<SelectionKey>,
    forward: bool,
) -> Option<SelectionKey> {
    let precedes = |left, right| if forward { left < right } else { left > right };
    let mut first = None;
    let mut next = None;
    for candidate in targets {
        if first.is_none_or(|first| precedes(candidate, first)) {
            first = Some(candidate);
        }
        if cursor.is_none_or(|cursor| precedes(cursor, candidate))
            && next.is_none_or(|next| precedes(candidate, next))
        {
            next = Some(candidate);
        }
    }
    next.or(first)
}

impl SceneRenderer {
    pub(super) fn sample_world_selection(&mut self, actions: Option<&PlayerActions>) {
        let Some((selection, runtime)) = self.world_selection.as_mut().zip(self.runtime.as_mut())
        else {
            return;
        };
        let (focused, activated) =
            actions.map_or((None, None), |actions| selection.sample(runtime, actions));
        runtime.set_world_selection(focused, activated);
        if self.behavior_machines {
            runtime.update_fixed_gameplay::<BehaviorMachines>(|machines| {
                machines.set_world_selection(focused, activated);
            });
        }
    }
}

#[cfg(test)]
mod tests;
