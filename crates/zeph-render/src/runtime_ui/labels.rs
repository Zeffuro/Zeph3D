use std::{
    collections::{BTreeMap, HashMap, btree_map::Entry},
    sync::Arc,
};

use zeph_asset::AssetId;
use zeph_text::{Format, Glyph, Typeface};
use zeph_ui::{Document, Node, WidgetId};

use super::{FONT_CELL, FONT_GRID, typefaces::LoadedTypeface};

pub(super) struct Labels {
    shaped: bool,
    layouts: BTreeMap<(WidgetId, Option<usize>), Layout>,
    typefaces: HashMap<AssetId, Arc<LoadedTypeface>>,
}

struct Layout {
    text: String,
    size: [f32; 2],
    wrap: bool,
    format: Format,
    typeface: Option<AssetId>,
    glyphs: Vec<Glyph>,
}

impl Layout {
    fn new(
        text: &str,
        size: [f32; 2],
        wrap: bool,
        face: Option<&Typeface>,
        typeface: Option<&AssetId>,
        format: Format,
    ) -> Self {
        Self {
            text: text.to_owned(),
            size,
            wrap,
            format,
            typeface: typeface.cloned(),
            glyphs: zeph_text::layout_formatted(text, size, wrap, face, format),
        }
    }
}

impl Labels {
    pub fn new(
        shaped: bool,
        document: &Document,
        loaded: &HashMap<AssetId, Arc<LoadedTypeface>>,
    ) -> Self {
        Self {
            shaped,
            layouts: BTreeMap::new(),
            typefaces: document
                .typefaces()
                .map(|id| (id.clone(), Arc::clone(&loaded[id])))
                .collect(),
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

    pub fn is_shaped(&self) -> bool {
        self.shaped
    }

    pub fn layout(
        &mut self,
        node: &Node,
        row: Option<usize>,
        text: &str,
        size: [f32; 2],
        wrap: bool,
        format: Format,
    ) -> &[Glyph] {
        let typeface = node.typeface.as_ref();
        let face = typeface.map(|id| self.typefaces[id].layout.as_ref());
        let cached = match self.layouts.entry((node.id, row)) {
            Entry::Vacant(slot) => {
                slot.insert(Layout::new(text, size, wrap, face, typeface, format))
            }
            Entry::Occupied(slot) => {
                let cached = slot.into_mut();
                if cached.text != text
                    || cached.size != size
                    || cached.wrap != wrap
                    || cached.format != format
                    || cached.typeface.as_ref() != typeface
                {
                    *cached = Layout::new(text, size, wrap, face, typeface, format);
                }
                cached
            }
        };
        &cached.glyphs
    }
}
