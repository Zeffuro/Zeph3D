use std::collections::{BTreeMap, btree_map::Entry};

use zeph_text::Glyph;
use zeph_ui::WidgetId;

use super::{FONT_CELL, FONT_GRID};

pub(super) struct Labels {
    shaped: bool,
    layouts: BTreeMap<WidgetId, Layout>,
}

struct Layout {
    text: String,
    size: [f32; 2],
    wrap: bool,
    glyphs: Vec<Glyph>,
}

impl Layout {
    fn new(text: &str, size: [f32; 2], wrap: bool) -> Self {
        Self {
            text: text.to_owned(),
            size,
            wrap,
            glyphs: zeph_text::layout(text, size[0], size[1], wrap),
        }
    }
}

impl Labels {
    pub fn new(shaped: bool) -> Self {
        Self {
            shaped,
            layouts: BTreeMap::new(),
        }
    }

    pub fn atlas_size(&self) -> [f32; 2] {
        if self.shaped {
            zeph_text::ATLAS_SIZE
        } else {
            FONT_GRID.map(|cells| cells * FONT_CELL)
        }
        .map(|px| px as f32)
    }

    pub fn layout(&mut self, id: WidgetId, text: &str, size: [f32; 2], wrap: bool) -> &[Glyph] {
        let cached = match self.layouts.entry(id) {
            Entry::Vacant(slot) => slot.insert(Layout::new(text, size, wrap)),
            Entry::Occupied(slot) => {
                let cached = slot.into_mut();
                if cached.text != text || cached.size != size || cached.wrap != wrap {
                    *cached = Layout::new(text, size, wrap);
                }
                cached
            }
        };
        &cached.glyphs
    }
}
