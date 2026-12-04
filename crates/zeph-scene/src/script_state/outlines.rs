use std::collections::HashMap;

use zeph_gameplay::OutlineStyle;

use super::ScriptState;
use crate::{EntityId, Runtime};

#[derive(Default)]
pub(crate) struct ScriptOutlines {
    styles: HashMap<EntityId, Entry>,
    dirty: Vec<EntityId>,
}

struct Entry {
    style: OutlineStyle,
    changed: bool,
}

impl ScriptOutlines {
    pub(crate) fn bind(&mut self, entity: EntityId, style: OutlineStyle) {
        self.styles.insert(
            entity,
            Entry {
                style,
                changed: false,
            },
        );
    }

    #[cfg(any(feature = "luau", feature = "wasm"))]
    pub(crate) fn retire(&mut self, entities: impl Iterator<Item = EntityId>) {
        let mut removed_dirty = false;
        for entity in entities {
            removed_dirty |= self
                .styles
                .remove(&entity)
                .is_some_and(|entry| entry.changed);
        }
        if removed_dirty {
            self.dirty.retain(|entity| self.styles.contains_key(entity));
        }
    }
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
            if !std::mem::replace(&mut current.changed, true) {
                self.dirty.push(entity);
            }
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
            .bind(entity, style);
        Ok(())
    }

    pub fn drain_script_outline_changes(&mut self, mut apply: impl FnMut(EntityId, OutlineStyle)) {
        if let Some(mut state) = self.resources.get_mut::<ScriptState>() {
            let outlines = &mut state.outlines;
            for entity in outlines.dirty.drain(..) {
                let entry = outlines
                    .styles
                    .get_mut(&entity)
                    .expect("dirty script outline");
                if std::mem::take(&mut entry.changed) {
                    apply(entity, entry.style);
                }
            }
        }
    }
}
