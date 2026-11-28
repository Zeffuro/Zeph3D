use crate::{Document, Node, Ui, Widget, WidgetId};

pub(crate) struct Sections {
    open: Vec<bool>,
    pub preview: Option<bool>,
}

impl Sections {
    pub fn new(document: &Document) -> Self {
        let mut sections = Self {
            open: Vec::new(),
            preview: None,
        };
        sections.reset(document);
        sections
    }

    pub fn reset(&mut self, document: &Document) {
        self.open.clear();
        self.open.extend(document.nodes.iter().map(|node| {
            matches!(
                node.kind,
                Widget::Section {
                    initially_open: true
                }
            )
        }));
    }

    pub fn is_open(&self, index: usize, node: &Node) -> bool {
        match self.preview {
            Some(true) => true,
            Some(false) => matches!(
                node.kind,
                Widget::Section {
                    initially_open: true
                }
            ),
            None => self.open[index],
        }
    }
}

pub(crate) fn header_height(node: &Node) -> f32 {
    (node.resolved_font_size(node.uses_proportional_text()) + 12.0).max(36.0)
}

impl Ui {
    pub fn section_open(&self, id: WidgetId) -> Option<bool> {
        let index = *self.index.ids.get(&id)?;
        let node = &self.document.nodes[index];
        matches!(node.kind, Widget::Section { .. }).then(|| self.sections.is_open(index, node))
    }

    pub(crate) fn toggle_section(&mut self, index: usize) {
        if self.sections.preview.is_some() {
            return;
        }
        let open = &mut self.sections.open[index];
        *open = !*open;
        let section = self.document.nodes[index].id;
        let layer = self.index.layers[index];
        let refocus = !*open
            && self
                .focus
                .get(&layer)
                .is_some_and(|id| is_descendant(&self.document, &self.index, *id, section));
        if !*open {
            self.pointers.retain(|_, capture| {
                !is_descendant(&self.document, &self.index, capture.widget, section)
            });
        }
        if refocus {
            self.change_focus(layer, section);
        }
        self.reflow();
        if self.focus() == Some(section) {
            self.reveal_focus(section);
        }
    }
}

fn is_descendant(
    document: &Document,
    index: &crate::document::Index,
    mut child: WidgetId,
    ancestor: WidgetId,
) -> bool {
    while let Some(parent) = document.nodes[index.ids[&child]].parent {
        if parent == ancestor {
            return true;
        }
        child = parent;
    }
    false
}

#[cfg(test)]
mod tests;
