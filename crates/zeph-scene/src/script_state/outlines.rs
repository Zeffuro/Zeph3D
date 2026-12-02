use std::collections::HashMap;

use zeph_gameplay::OutlineStyle;

use super::ScriptState;
use crate::{EntityId, Runtime};

#[derive(Default)]
pub(crate) struct ScriptOutlines {
    styles: HashMap<EntityId, Entry>,
    changed: bool,
}

struct Entry {
    style: OutlineStyle,
    changed: bool,
}

#[cfg(any(feature = "luau", feature = "wasm"))]
impl ScriptOutlines {
    pub(crate) fn get(&self, entity: EntityId) -> Option<OutlineStyle> {
        self.styles.get(&entity).map(|e| e.style)
    }

    pub(crate) fn update(&mut self, entity: EntityId, style: OutlineStyle) {
        let current = self
            .styles
            .get_mut(&entity)
            .expect("validated script outline");
        if current.style != style {
            current.style = style;
            current.changed = true;
            self.changed = true;
        }
    }
}

impl Runtime {
    pub fn bind_script_outline(
        &mut self,
        entity: EntityId,
        style: OutlineStyle,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(style.is_valid(), "invalid script outline appearance");
        self.ensure_script_state();
        self.resources
            .get_mut::<ScriptState>()
            .expect("script state")
            .outlines
            .styles
            .insert(
                entity,
                Entry {
                    style,
                    changed: false,
                },
            );
        Ok(())
    }

    pub fn drain_script_outline_changes(&mut self, mut apply: impl FnMut(EntityId, OutlineStyle)) {
        if let Some(mut state) = self.resources.get_mut::<ScriptState>()
            && state.outlines.changed
        {
            let outlines = &mut state.outlines;
            for (&entity, entry) in &mut outlines.styles {
                if std::mem::take(&mut entry.changed) {
                    apply(entity, entry.style);
                }
            }
            outlines.changed = false;
        }
    }
}
