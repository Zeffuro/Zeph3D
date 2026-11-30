use super::{Layer, Menu, PointerPhase};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TouchScope {
    #[default]
    Gameplay,
    Menu(Layer),
    PointerOnly,
    TextEntry,
}

impl Menu {
    pub fn touch_scope(&self) -> TouchScope {
        let policy = self.ui.layer_policy();
        if self.ui.editing_text() {
            TouchScope::TextEntry
        } else if policy.capture_gameplay {
            TouchScope::Menu(self.ui.layer())
        } else if policy.capture_pointer {
            TouchScope::PointerOnly
        } else {
            TouchScope::Gameplay
        }
    }

    pub fn owns_touch_pointer(&self, id: u64, phase: PointerPhase, point: [f32; 2]) -> bool {
        self.ui.captures(id)
            || matches!(phase, PointerPhase::Down)
                && (matches!(
                    self.touch_scope(),
                    TouchScope::PointerOnly | TouchScope::TextEntry
                ) || self.ui.pointer_item_at(point).is_some()
                    || self.ui.scroll_panel_at(point).is_some())
    }
}
