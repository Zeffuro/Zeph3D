use anyhow::{Result, ensure};
use zeph_gameplay::{UiActivation, valid_gameplay_name};

use super::ScriptState;
use crate::Runtime;

const MAX_PENDING: usize = 32;

#[derive(Default)]
pub(crate) struct UiEvents {
    pub enabled: bool,
    pending: Vec<UiActivation>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    active: Vec<UiActivation>,
    #[cfg(any(feature = "luau", feature = "wasm"))]
    tick: Option<u64>,
}

impl UiEvents {
    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub fn at_tick(&mut self, tick: u64) -> &[UiActivation] {
        if self.tick != Some(tick) {
            self.tick = Some(tick);
            self.active.clear();
            std::mem::swap(&mut self.pending, &mut self.active);
        }
        &self.active
    }
}

impl Runtime {
    pub fn enable_ui_activations(&mut self) -> Result<()> {
        ensure!(
            !self.fixed_started,
            "UI activations must be configured before the first update"
        );
        self.ensure_script_state();
        self.resources
            .get_mut::<ScriptState>()
            .unwrap()
            .ui_events
            .enabled = true;
        Ok(())
    }

    pub fn publish_ui_activation(&mut self, name: &str) -> Result<()> {
        ensure!(
            valid_gameplay_name(name.as_bytes()),
            "invalid UI signal {name:?}"
        );
        let mut state = self
            .resources
            .get_mut::<ScriptState>()
            .filter(|state| state.ui_events.enabled)
            .ok_or_else(|| anyhow::anyhow!("scene has no UI signals"))?;
        let pending = &mut state.ui_events.pending;
        if pending.len() == MAX_PENDING {
            pending.remove(0);
        }
        pending.push(UiActivation { name: name.into() });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_activations_cannot_be_enabled_after_a_fixed_update() -> Result<()> {
        let mut runtime = Runtime::default();
        let timing = runtime.advance_current_pose(std::time::Duration::from_millis(100))?;
        assert!(timing.time.tick > 0);
        assert!(runtime.enable_ui_activations().is_err());
        Ok(())
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    #[test]
    fn ui_signal_events_are_ordered_bounded_and_shared_for_one_tick() -> Result<()> {
        let mut runtime = Runtime::default();
        runtime.enable_ui_activations()?;
        assert!(runtime.publish_ui_activation("Invalid").is_err());
        for index in 0..34 {
            runtime.publish_ui_activation(&format!("press-{index}"))?;
        }
        let mut state = runtime.resources.get_mut::<ScriptState>().unwrap();
        let events = state.ui_events.at_tick(1);
        assert_eq!(events.len(), 32);
        assert_eq!(&*events[0].name, "press-2");
        assert_eq!(&*events[31].name, "press-33");
        assert_eq!(state.ui_events.at_tick(1).len(), 32);
        assert!(state.ui_events.at_tick(2).is_empty());
        Ok(())
    }
}
