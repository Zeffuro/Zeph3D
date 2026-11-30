use std::{ops::Range, sync::Arc};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;
use zeph_asset::AssetId;
use zeph_text::{EditLine, Glyph, Typeface};

use crate::{Item, Node, Rect, Ui, Widget, WidgetId};

pub const MAX_ENTRY_BYTES: usize = 64;

pub fn entry_prefix(text: &str, bytes: usize) -> &str {
    let end = text
        .grapheme_indices(true)
        .map(|(start, grapheme)| start + grapheme.len())
        .take_while(|end| *end <= bytes)
        .last()
        .unwrap_or(0);
    &text[..end]
}

pub fn entry_char(ch: char) -> bool {
    !ch.is_control() && !matches!(ch, '\u{2028}' | '\u{2029}')
}

pub(crate) fn validate_entry(value: &str) -> Result<()> {
    ensure!(
        value.len() <= MAX_ENTRY_BYTES && value.chars().all(entry_char),
        "profile name must be single-line UTF-8 and at most {MAX_ENTRY_BYTES} bytes"
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TextMotion {
    Left,
    Right,
    Start,
    End,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum TextEdit {
    Insert {
        text: String,
    },
    Move {
        motion: TextMotion,
        extend: bool,
    },
    Backspace,
    Delete,
    SelectAll,
    Commit,
    Cancel,
    Next {
        backwards: bool,
    },
    Preedit {
        text: String,
        cursor: Option<[usize; 2]>,
    },
    ImeCommit {
        text: String,
    },
}

impl TextEdit {
    pub fn from_text_input(text: &str, unicode: bool) -> Option<Self> {
        if text.is_empty() || (!unicode && !text.is_ascii()) || !text.chars().all(entry_char) {
            return None;
        }
        let text = entry_prefix(text, MAX_ENTRY_BYTES);
        (!text.is_empty()).then(|| Self::Insert {
            text: text.to_owned(),
        })
    }
}

#[derive(Serialize)]
pub struct TextView<'a> {
    pub text: &'a str,
    pub caret: Option<usize>,
    pub selection: Range<usize>,
    pub first: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composition: Option<Range<usize>>,
    #[serde(skip)]
    pub bounds: Rect,
    pub glyph_size: f32,
    #[serde(skip)]
    pub text_top: f32,
    #[serde(skip)]
    pub caret_x: Option<f32>,
    #[serde(skip)]
    pub selection_x: [f32; 2],
    #[serde(skip)]
    pub composition_x: Option<[f32; 2]>,
    #[serde(skip)]
    pub scroll: f32,
    #[serde(skip)]
    pub glyphs: Option<&'a [Glyph]>,
    #[serde(skip)]
    pub bitmap: &'a str,
}

#[derive(Default)]
pub(crate) struct Entry {
    value: String,
    geometry: Geometry,
    face: Option<EntryFace>,
    draft: Option<Draft>,
    unicode: bool,
}

struct EntryFace {
    id: AssetId,
    typeface: Arc<Typeface>,
    geometry: Geometry,
    extents: [f32; 2],
}

impl Entry {
    fn face(&self, node: &Node) -> Option<&EntryFace> {
        self.face
            .as_ref()
            .filter(|face| Some(&face.id) == node.typeface.as_ref())
    }

    fn saved_geometry(&self, node: &Node) -> &Geometry {
        self.face(node)
            .map_or(&self.geometry, |face| &face.geometry)
    }
}

#[derive(Default)]
struct Geometry {
    line: EditLine,
    bitmap: String,
}

impl Geometry {
    fn new(text: &str, unicode: bool, typeface: Option<&Typeface>) -> Self {
        if unicode {
            return Self {
                line: zeph_text::edit_line_with_typeface(text, typeface),
                bitmap: String::new(),
            };
        }
        let mut layout = Self::default();
        for (index, (byte, cluster)) in text.grapheme_indices(true).enumerate() {
            layout.line.stops.push((byte, index as f32));
            let display = match cluster.as_bytes() {
                &[byte @ 32..=126] => char::from(byte),
                _ => '?',
            };
            layout.bitmap.push(display);
        }
        layout
            .line
            .stops
            .push((text.len(), layout.bitmap.len() as f32));
        layout
    }

    fn x(&self, byte: usize) -> f32 {
        let stops = &self.line.stops;
        stops
            .get(
                stops
                    .partition_point(|(start, _)| *start <= byte)
                    .saturating_sub(1),
            )
            .map_or(0.0, |(_, x)| *x)
    }

    fn byte_at(&self, x: f32) -> usize {
        self.line
            .stops
            .iter()
            .min_by(|(_, a), (_, b)| (x - a).abs().total_cmp(&(x - b).abs()))
            .map_or(0, |(byte, _)| *byte)
    }

    fn forward_stop(&self, byte: usize) -> usize {
        let stops = &self.line.stops;
        stops
            .get(stops.partition_point(|(start, _)| *start < byte))
            .or_else(|| stops.last())
            .map_or(0, |(start, _)| *start)
    }
}

struct Composition {
    display: String,
    geometry: Geometry,
    marked: Range<usize>,
    selection: Range<usize>,
    caret: Option<usize>,
}

struct Draft {
    widget: WidgetId,
    text: String,
    geometry: Geometry,
    typeface: Option<Arc<Typeface>>,
    anchor: usize,
    caret: usize,
    scroll: f32,
    composition: Option<Composition>,
}

impl Draft {
    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn previous(&self) -> usize {
        let stops = &self.geometry.line.stops;
        stops[stops
            .partition_point(|(byte, _)| *byte < self.caret)
            .saturating_sub(1)]
        .0
    }

    fn next(&self) -> usize {
        self.geometry.forward_stop(self.caret + 1)
    }

    fn insert(&mut self, text: &str, unicode: bool) -> Result<bool> {
        validate_entry(text)?;
        ensure!(
            unicode || text.is_ascii(),
            "this profile field accepts printable ASCII"
        );
        let selection = self.selection();
        let available = MAX_ENTRY_BYTES - (self.text.len() - selection.len());
        let insert = entry_prefix(text, available);
        let cleared = self.composition.take().is_some();
        if insert.is_empty() {
            return Ok(cleared);
        }
        let end = selection.start + insert.len();
        self.text.replace_range(selection, insert);
        self.geometry = Geometry::new(&self.text, unicode, self.typeface.as_deref());
        self.caret = self.geometry.forward_stop(end);
        self.anchor = self.caret;
        Ok(true)
    }

    fn preedit(&mut self, text: &str, cursor: Option<[usize; 2]>, unicode: bool) -> Result<bool> {
        ensure!(unicode, "this profile field does not support composition");
        validate_entry(text)?;
        if let Some([start, end]) = cursor {
            ensure!(
                start <= end && text.is_char_boundary(start) && text.is_char_boundary(end),
                "invalid UTF-8 byte range for composition cursor"
            );
        }
        if text.is_empty() {
            return Ok(self.composition.take().is_some());
        }
        let selection = self.selection();
        let available = MAX_ENTRY_BYTES - (self.text.len() - selection.len());
        let insert = entry_prefix(text, available);
        if insert.is_empty() {
            return Ok(self.composition.take().is_some());
        }
        let start = selection.start;
        let mut display = self.text.clone();
        display.replace_range(selection, insert);
        let geometry = Geometry::new(&display, true, self.typeface.as_deref());
        let marked = start..start + insert.len();
        let focus = cursor.map(|[left, right]| {
            let at = |byte: usize| geometry.forward_stop(start + byte.min(insert.len()));
            at(left)..at(right)
        });
        let caret = focus.as_ref().map(|range| range.end);
        self.composition = Some(Composition {
            display,
            geometry,
            marked,
            selection: focus.unwrap_or(start..start),
            caret,
        });
        Ok(true)
    }

    fn edit(&mut self, action: &TextEdit, unicode: bool) -> Result<bool> {
        match action {
            TextEdit::Insert { text } => return self.insert(text, unicode),
            TextEdit::ImeCommit { text } => {
                ensure!(unicode, "this profile field does not support composition");
                return self.insert(text, unicode);
            }
            TextEdit::Preedit { text, cursor } => return self.preedit(text, *cursor, unicode),
            _ if self.composition.is_some() => return Ok(false),
            _ => {}
        }
        let selection = self.selection();
        let start = (self.caret, self.anchor);
        let changed = match action {
            TextEdit::Backspace | TextEdit::Delete => {
                let range = if !selection.is_empty() {
                    selection
                } else if matches!(action, TextEdit::Backspace) {
                    self.previous()..self.caret
                } else {
                    self.caret..self.next()
                };
                if range.is_empty() {
                    return Ok(false);
                }
                let caret = range.start;
                self.text.replace_range(range, "");
                self.geometry = Geometry::new(&self.text, unicode, self.typeface.as_deref());
                self.caret = self.geometry.forward_stop(caret);
                self.anchor = self.caret;
                true
            }
            TextEdit::Move { motion, extend } => {
                self.caret = match motion {
                    TextMotion::Start => 0,
                    TextMotion::End => self.text.len(),
                    TextMotion::Left if !extend && !selection.is_empty() => selection.start,
                    TextMotion::Right if !extend && !selection.is_empty() => selection.end,
                    TextMotion::Left => self.previous(),
                    TextMotion::Right => self.next(),
                };
                if !extend {
                    self.anchor = self.caret;
                }
                false
            }
            TextEdit::SelectAll => {
                self.anchor = 0;
                self.caret = self.text.len();
                false
            }
            _ => unreachable!(),
        };
        Ok(changed || start != (self.caret, self.anchor))
    }
}

fn field(item: &Item, scale: f32, font_size: f32, extents: [f32; 2]) -> (Rect, f32, f32) {
    let padding = (8.0 * scale).min(item.rect.size()[0] * 0.5);
    let bounds = Rect {
        min: [item.rect.min[0] + padding, item.rect.min[1]],
        max: [item.rect.max[0] - padding, item.rect.max[1]],
    };
    let height = bounds.size()[1];
    let size = (font_size * scale).min(height / (extents[1] - extents[0]));
    let top = -extents[0] * size;
    let bottom = (height - extents[1] * size).max(top);
    let offset = ((height - size) * 0.5).clamp(top, bottom);
    (bounds, size, bounds.min[1] + offset)
}

impl Ui {
    pub fn enable_unicode_entry(&mut self) {
        self.entry.unicode = true;
        self.entry.geometry = Geometry::new(&self.entry.value, true, None);
    }

    pub(crate) fn set_entry_typeface(&mut self, id: AssetId, typeface: Arc<Typeface>) {
        self.finish_entry(false);
        if !self.entry.unicode {
            self.enable_unicode_entry();
        }
        let geometry = Geometry::new(&self.entry.value, true, Some(&typeface));
        let extents = zeph_text::edit_line_extents(Some(&typeface));
        self.entry.face = Some(EntryFace {
            id,
            typeface,
            geometry,
            extents,
        });
        self.invalidate_paint();
    }

    pub fn text_ime(&self) -> bool {
        self.entry.unicode && self.editing_text()
    }

    pub fn composing_text(&self) -> bool {
        self.entry
            .draft
            .as_ref()
            .is_some_and(|draft| draft.composition.is_some())
    }

    pub fn text_ime_area(&self) -> Option<(Rect, Rect)> {
        if !self.text_ime() {
            return None;
        }
        let id = self.entry_widget()?;
        let view = self.text_view(id)?;
        let clip = self.item(id)?.clip.intersect(view.bounds);
        if clip.is_empty() {
            return None;
        }
        let x = (view.bounds.min[0]
            + (view
                .caret_x
                .unwrap_or_else(|| view.composition_x.map_or(0.0, |range| range[1]))
                - view.scroll)
                * view.glyph_size)
            .clamp(clip.min[0], clip.max[0]);
        Some((
            clip,
            Rect {
                min: [x, clip.min[1]],
                max: [x + 1.0, clip.max[1]],
            },
        ))
    }

    pub fn text_view(&self, id: WidgetId) -> Option<TextView<'_>> {
        let item = self.item(id)?;
        let node = &self.document.nodes[item.node_index];
        if node.kind != Widget::TextEntry {
            return None;
        }
        let extents = if self.entry.unicode && (node.font_size.is_some() || node.typeface.is_some())
        {
            self.entry
                .face(node)
                .map_or_else(|| zeph_text::edit_line_extents(None), |face| face.extents)
        } else {
            [0.0, 1.0]
        };
        let (bounds, glyph_size, text_top) =
            field(item, self.scale(), node.font_size.unwrap_or(12.0), extents);
        let draft = self.entry.draft.as_ref().filter(|draft| draft.widget == id);
        let (text, geometry, caret, selection, composition) = match draft {
            Some(Draft {
                composition: Some(active),
                ..
            }) => (
                active.display.as_str(),
                &active.geometry,
                active.caret,
                active.selection.clone(),
                Some(active.marked.clone()),
            ),
            Some(draft) => (
                draft.text.as_str(),
                &draft.geometry,
                Some(draft.caret),
                draft.selection(),
                None,
            ),
            None => (
                self.entry.value.as_str(),
                self.entry.saved_geometry(node),
                None,
                0..0,
                None,
            ),
        };
        let x_range = |range: &Range<usize>| [geometry.x(range.start), geometry.x(range.end)];
        let caret_x = caret.map(|byte| geometry.x(byte));
        let composition_x = composition.as_ref().map(|range| {
            [
                geometry.x(range.start),
                geometry.x(geometry.forward_stop(range.end)),
            ]
        });
        let active = caret_x.or_else(|| composition_x.map(|range| range[1]));
        let scroll = active.map_or(0.0, |x| {
            let columns = (bounds.size()[0] / glyph_size.max(f32::EPSILON) - 0.15).max(0.0);
            let clipped = (x - columns).max(0.0);
            let min = if self.entry.unicode {
                clipped
            } else {
                clipped.ceil()
            };
            draft.map_or(0.0, |draft| draft.scroll).clamp(min.min(x), x)
        });
        let first = geometry.byte_at(scroll);
        let slot = geometry
            .line
            .stops
            .partition_point(|(byte, _)| *byte < first);
        Some(TextView {
            text,
            caret,
            selection_x: x_range(&selection),
            selection,
            first,
            composition,
            bounds,
            glyph_size,
            text_top,
            caret_x,
            composition_x,
            scroll,
            glyphs: self.entry.unicode.then_some(&geometry.line.glyphs),
            bitmap: geometry.bitmap.get(slot..).unwrap_or(""),
        })
    }

    pub fn editing_text(&self) -> bool {
        self.entry.draft.is_some()
    }

    pub fn selected_entry_text(&self) -> Option<&str> {
        let draft = self.entry.draft.as_ref()?;
        if draft.composition.is_some() {
            return None;
        }
        let selection = draft.selection();
        (!selection.is_empty()).then(|| &draft.text[selection])
    }

    pub(crate) fn entry_widget(&self) -> Option<WidgetId> {
        self.entry.draft.as_ref().map(|draft| draft.widget)
    }

    pub(crate) fn update_entry(&mut self, value: &str) {
        if self.entry.value != value {
            value.clone_into(&mut self.entry.value);
            self.entry.geometry = Geometry::new(value, self.entry.unicode, None);
            if let Some(face) = &mut self.entry.face {
                face.geometry = Geometry::new(value, true, Some(&face.typeface));
            }
            self.invalidate_paint();
        }
    }

    pub(crate) fn begin_entry(&mut self, id: WidgetId) -> bool {
        let Some(node) = self
            .item(id)
            .map(|item| &self.document.nodes[item.node_index])
        else {
            return false;
        };
        if node.kind != Widget::TextEntry {
            return false;
        }
        if !self.editing_text() {
            let caret = self.entry.value.len();
            let typeface = self.entry.face(node).map(|face| Arc::clone(&face.typeface));
            self.entry.draft = Some(Draft {
                widget: id,
                text: self.entry.value.clone(),
                geometry: Geometry::new(&self.entry.value, self.entry.unicode, typeface.as_deref()),
                typeface,
                caret,
                anchor: caret,
                scroll: 0.0,
                composition: None,
            });
            self.reveal_entry();
            self.invalidate_paint();
        }
        true
    }

    pub(crate) fn finish_entry(&mut self, commit: bool) -> Option<String> {
        let draft = self.entry.draft.take()?;
        self.invalidate_paint();
        commit.then_some(draft.text)
    }

    pub(crate) fn cancel_text_composition(&mut self) -> bool {
        if let Some(draft) = &mut self.entry.draft
            && draft.composition.take().is_some()
        {
            self.reveal_entry();
            self.invalidate_paint();
            return true;
        }
        false
    }

    pub(crate) fn edit_entry(&mut self, edit: &TextEdit) -> Result<bool> {
        let Some(draft) = &mut self.entry.draft else {
            return Ok(false);
        };
        if draft.edit(edit, self.entry.unicode)? {
            self.reveal_entry();
            self.invalidate_paint();
        }
        Ok(true)
    }

    fn reveal_entry(&mut self) {
        let Some(scroll) = self
            .entry_widget()
            .and_then(|id| self.text_view(id))
            .map(|view| view.scroll)
        else {
            return;
        };
        if let Some(draft) = &mut self.entry.draft {
            draft.scroll = scroll;
        }
    }

    pub(crate) fn focus_text_at(&mut self, id: WidgetId, x: f32) {
        if !self.composing_text()
            && let Some(caret) = self.entry_position(id, x)
        {
            self.begin_entry(id);
            self.set_entry_caret(caret, false);
        }
    }

    pub(crate) fn extend_text_at(&mut self, id: WidgetId, x: f32) {
        if self.entry_widget() == Some(id)
            && !self.composing_text()
            && let Some(caret) = self.entry_position(id, x)
        {
            self.set_entry_caret(caret, true);
        }
    }

    fn entry_position(&self, id: WidgetId, x: f32) -> Option<usize> {
        let view = self.text_view(id)?;
        let offset = (x - view.bounds.min[0]) / view.glyph_size.max(f32::EPSILON);
        let node = &self.document.nodes[self.item(id)?.node_index];
        let geometry = self
            .entry
            .draft
            .as_ref()
            .filter(|draft| draft.widget == id)
            .map_or_else(|| self.entry.saved_geometry(node), |draft| &draft.geometry);
        Some(geometry.byte_at(view.scroll + offset))
    }

    fn set_entry_caret(&mut self, caret: usize, extend: bool) {
        let Some(draft) = &mut self.entry.draft else {
            return;
        };
        let anchor = if extend { draft.anchor } else { caret };
        if (draft.caret, draft.anchor) != (caret, anchor) {
            draft.caret = caret;
            draft.anchor = anchor;
            self.reveal_entry();
            self.invalidate_paint();
        }
    }
}
