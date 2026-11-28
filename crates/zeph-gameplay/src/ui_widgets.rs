use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UiWidgetState {
    pub visible: bool,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UiWidgetPatch {
    pub visible: Option<bool>,
    pub enabled: Option<bool>,
}

impl UiWidgetPatch {
    pub fn apply(self, state: &mut UiWidgetState) -> bool {
        let updated = UiWidgetState {
            visible: self.visible.unwrap_or(state.visible),
            enabled: self.enabled.unwrap_or(state.enabled),
        };
        let changed = *state != updated;
        *state = updated;
        changed
    }
}

pub type UiWidgetStates = BTreeMap<String, UiWidgetState>;
pub type UiWidgetPatches = BTreeMap<String, UiWidgetPatch>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UiActivation {
    pub name: Box<str>,
}
