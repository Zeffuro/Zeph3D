use eframe::egui::{self, RichText};
use zeph_render::editing::{EditCommand, ReparentMode};
use zeph_render::{EntityEditorState, EntityScene};

use super::{ACCENT, EntityEditor, MUTED};

mod pointer;
mod row;
mod state;
#[cfg(test)]
mod tests;

use pointer::PointerFrame;
pub(super) use pointer::RowDrag;
use row::RowFrame;

enum RowAction {
    Select(String),
    Toggle(usize),
    AddChild(String),
    BeginRename(String),
    Duplicate(String),
    Copy(String),
    Delete(String),
    EndRename,
    Rename {
        entity: String,
        name: String,
    },
    SetEditorState {
        entity: String,
        state: EntityEditorState,
    },
    Reparent {
        entity: String,
        parent: Option<String>,
        mode: ReparentMode,
    },
}

pub enum HierarchyAction {
    Edit(Box<EditCommand>),
    Copy(String),
    PasteAtRoot,
}

impl HierarchyAction {
    fn edit(command: EditCommand) -> Self {
        Self::Edit(Box::new(command))
    }
}

pub(super) struct InlineRename {
    entity: String,
    original: String,
    name: String,
    focus: bool,
}

enum RenameEnd {
    Cancel,
    Blur,
    Confirm,
}

impl InlineRename {
    pub(super) fn matches(&self, tree: &super::Tree) -> bool {
        tree.index(&self.entity)
            .is_some_and(|node| !tree.is_locked(node) && tree.name(node) == self.original)
    }

    fn show(&mut self, ui: &mut egui::Ui, height: f32) -> Option<RenameEnd> {
        if !self.focus && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            return Some(RenameEnd::Cancel);
        }
        let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
        let response = ui.add_sized(
            [ui.available_width().max(0.0), height],
            egui::TextEdit::singleline(&mut self.name).char_limit(120),
        );
        if self.focus {
            self.focus = false;
            response.request_focus();
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id) {
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(self.name.chars().count()),
                    )));
                state.store(ui.ctx(), response.id);
            }
            ui.ctx().request_repaint();
            return None;
        }
        (response.lost_focus() || !response.has_focus()).then_some(if enter {
            RenameEnd::Confirm
        } else {
            RenameEnd::Blur
        })
    }
}

impl EntityEditor {
    pub fn report_drop_error(ui: &egui::Ui, scene_id: &str, message: String) {
        let id = ui.make_persistent_id(("hierarchy-drop-error", scene_id));
        ui.data_mut(|data| data.insert_temp(id, message));
        ui.ctx().request_repaint();
    }

    pub fn rename_focused_row(&mut self, ctx: &egui::Context) -> bool {
        if self
            .hierarchy_focus
            .is_none_or(|id| !ctx.memory(|memory| memory.has_focus(id)))
        {
            return false;
        }
        let Some(entity) = self
            .selected()
            .filter(|id| self.tree.row_index(id).is_some())
            .map(str::to_owned)
        else {
            return false;
        };
        self.begin_rename(entity)
    }

    fn begin_rename(&mut self, entity: String) -> bool {
        let Some(node) = self
            .tree
            .index(&entity)
            .filter(|&node| !self.tree.is_locked(node))
        else {
            return false;
        };
        let name = self.tree.name(node).to_owned();
        self.rename = Some(InlineRename {
            entity,
            original: name.clone(),
            name,
            focus: true,
        });
        true
    }

    pub fn browser(
        &mut self,
        ui: &mut egui::Ui,
        scene_id: &str,
        scene: &EntityScene,
    ) -> Option<HierarchyAction> {
        #[cfg(test)]
        {
            self.rows_drawn = 0..0;
        }
        self.hierarchy_focus = None;
        self.ensure_scene(scene_id, scene);
        let mut pointer = PointerFrame::read(ui, self.hierarchy_drag.take(), &self.tree.drag_scope);
        let mut paste_at_root = false;
        let (add_root, add_child) = ui
            .horizontal_wrapped(|ui| {
                let root = ui
                    .push_id(("hierarchy-root", scene_id), |ui| ui.button("Add root"))
                    .inner
                    .on_hover_text(
                        "Add a root entity. Drop here to move an entity to the scene root and Keep World. Hold Alt to Keep Local.",
                    );
                root.context_menu(|ui| {
                    if ui.button("Paste at scene root").clicked() {
                        paste_at_root = true;
                        ui.close();
                    }
                });
                if let Some(frame) = &mut pointer {
                    frame.row(
                        root.rect.intersect(ui.clip_rect()),
                        None,
                        &self.tree.drag_scope,
                        false,
                    );
                }
                let selected = self.selected();
                let child = ui
                    .add_enabled(selected.is_some(), egui::Button::new("Add child"))
                    .clicked();
                if ui
                    .add_enabled(selected.is_some(), egui::Button::new("Reveal"))
                    .clicked()
                {
                    self.reveal_selected();
                }
                if ui
                    .add_enabled(self.selected().is_some(), egui::Button::new("Clear"))
                    .clicked()
                {
                    self.select_entity(scene_id, scene, None, false);
                    ui.ctx().request_repaint();
                }
                (root.clicked(), child)
            })
            .inner;
        if paste_at_root {
            return Some(HierarchyAction::PasteAtRoot);
        }
        if add_root || add_child {
            let parent = self.selected().filter(|_| add_child).map(str::to_owned);
            return Some(HierarchyAction::edit(EditCommand::CreateEntity {
                scene: scene_id.to_owned(),
                entity: self.new_entity(parent),
            }));
        }
        let notice = ui.make_persistent_id(("hierarchy-drop-error", scene_id));
        if let Some(message) = ui.data(|data| data.get_temp::<String>(notice)) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().error_fg_color, &message);
                if ui.small_button("Dismiss").clicked() {
                    ui.data_mut(|data| data.remove::<String>(notice));
                }
            });
        }

        if scene.entities.is_empty() {
            ui.label(RichText::new("No entities").color(MUTED));
            return None;
        }
        if ui
            .add(
                egui::TextEdit::singleline(self.tree.filter_mut())
                    .id_salt(("entity-filter", scene_id))
                    .hint_text("Filter entities")
                    .desired_width(f32::INFINITY),
            )
            .changed()
        {
            self.tree.rebuild_rows();
        }
        if self.tree.rows().is_empty() {
            ui.label(RichText::new("No matching entities").color(MUTED));
            return None;
        }

        let focus = ui.interact(
            ui.available_rect_before_wrap(),
            ui.make_persistent_id(("entity-tree-focus", scene_id)),
            egui::Sense::focusable_noninteractive(),
        );
        self.hierarchy_focus = ui.is_enabled().then_some(focus.id);
        if focus.has_focus() {
            self.navigate(ui, &focus, scene);
        }
        let reveal = self.reveal.take().and_then(|id| self.tree.row_index(&id));
        let row_height = ui.spacing().interact_size.y.max(22.0);
        let mut rename = self.rename.take().filter(|_| ui.is_enabled());
        // Keep the scrollbar hit area clear of the row controls.
        ui.spacing_mut().scroll.floating = false;
        let output = egui::ScrollArea::vertical()
            .id_salt(("entity-tree", scene_id))
            .animated(false)
            .show_rows(ui, row_height, self.tree.rows().len(), |ui, visible| {
                if let Some(position) = reveal {
                    let pitch = row_height + ui.spacing().item_spacing.y;
                    let top =
                        ui.max_rect().top() + (position as f32 - visible.start as f32) * pitch;
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(ui.max_rect().left(), top),
                        egui::vec2(0.0, row_height),
                    );
                    ui.scroll_to_rect(rect, None);
                }
                #[cfg(test)]
                let drawn = visible.clone();
                let mut action = None;
                let mut frame = RowFrame {
                    height: row_height,
                    rename: &mut rename,
                    pointer: pointer.as_mut(),
                    paints: Vec::with_capacity(visible.len()),
                };
                for row in &self.tree.rows()[visible] {
                    if let Some(event) = self.show_row(ui, scene, *row, &mut frame) {
                        action = Some(event);
                    }
                }
                #[cfg(test)]
                {
                    self.rows_drawn = drawn;
                }
                (action, frame.paints)
            });
        let (row_action, paints) = output.inner;
        self.rename = rename;
        let action = if let Some(frame) = pointer {
            let result = frame.finish(ui, &self.tree, scene);
            self.hierarchy_drag = result.capture;
            if let Some(message) = result.rejected {
                Self::report_drop_error(ui, scene_id, message.to_owned());
            }
            if result.dragging {
                result.action
            } else {
                row_action
            }
        } else {
            row_action
        };
        match &action {
            Some(RowAction::Select(id)) => {
                let modifiers = ui.input(|input| input.modifiers);
                self.select_row(scene, id, modifiers.command, modifiers.shift);
            }
            Some(RowAction::BeginRename(id)) => {
                self.select_row(scene, id, false, false);
                self.begin_rename(id.clone());
            }
            _ => {}
        }
        for row in paints {
            row.paint(self);
        }
        if let Some(action) = action {
            focus.request_focus();
            match action {
                RowAction::Select(_) | RowAction::BeginRename(_) | RowAction::EndRename => {}
                RowAction::Toggle(node) => self.tree.toggle(node),
                RowAction::AddChild(parent) => {
                    return Some(HierarchyAction::edit(EditCommand::CreateEntity {
                        scene: scene_id.to_owned(),
                        entity: self.new_entity(Some(parent)),
                    }));
                }
                RowAction::Rename { entity, name } => {
                    return Some(HierarchyAction::edit(EditCommand::RenameEntity {
                        scene: scene_id.to_owned(),
                        entity,
                        name,
                    }));
                }
                RowAction::Duplicate(entity) => {
                    return Some(HierarchyAction::edit(EditCommand::DuplicateEntities {
                        scene: scene_id.to_owned(),
                        entities: vec![entity],
                    }));
                }
                RowAction::Copy(entity) => return Some(HierarchyAction::Copy(entity)),
                RowAction::Delete(entity) => {
                    return Some(HierarchyAction::edit(EditCommand::DeleteEntity {
                        scene: scene_id.to_owned(),
                        entity,
                    }));
                }
                RowAction::SetEditorState { entity, state } => {
                    return Some(HierarchyAction::edit(EditCommand::SetEntityEditorState {
                        scene: scene_id.to_owned(),
                        entity,
                        state,
                    }));
                }
                RowAction::Reparent {
                    entity,
                    parent,
                    mode,
                } => {
                    ui.data_mut(|data| data.remove::<String>(notice));
                    return Some(HierarchyAction::edit(EditCommand::ReparentEntity {
                        scene: scene_id.to_owned(),
                        entity,
                        parent,
                        mode,
                    }));
                }
            }
            ui.ctx().request_repaint();
        }
        None
    }

    fn navigate(&mut self, ui: &mut egui::Ui, focus: &egui::Response, scene: &EntityScene) {
        use egui::Key;

        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                focus.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                    ..Default::default()
                },
            );
        });
        let modifiers = ui.input(|input| input.modifiers);
        if modifiers.alt || modifiers.command {
            return;
        }
        let key = ui.input_mut(|input| {
            [
                Key::ArrowUp,
                Key::ArrowDown,
                Key::ArrowLeft,
                Key::ArrowRight,
                Key::Home,
                Key::End,
                Key::Escape,
            ]
            .into_iter()
            .find(|key| input.consume_key(modifiers, *key))
        });
        let Some(key) = key else {
            return;
        };
        if key == Key::Escape {
            self.clear_selection();
            ui.ctx().request_repaint();
            return;
        }

        let rows = self.tree.rows();
        let active = self.selected().and_then(|id| self.tree.row_index(id));
        let selectable = |&index: &usize| !self.tree.is_locked(rows[index].node);
        let position = match (key, active) {
            (Key::End, _) => (0..rows.len()).rev().find(selectable),
            (Key::Home, _) | (Key::ArrowUp | Key::ArrowDown, None) => {
                (0..rows.len()).find(selectable)
            }
            (Key::ArrowUp, Some(index)) => (0..index).rev().find(selectable),
            (Key::ArrowDown, Some(index)) => (index + 1..rows.len()).find(selectable),
            (Key::ArrowLeft | Key::ArrowRight, Some(index)) => {
                let node = rows[index].node;
                let right = key == Key::ArrowRight;
                if !self.tree.filtered()
                    && self.tree.has_children(node)
                    && self.tree.is_collapsed(node) == right
                {
                    self.tree.toggle(node);
                    ui.ctx().request_repaint();
                    return;
                }
                if right {
                    (index + 1..rows.len())
                        .take_while(|&child| rows[child].depth > rows[index].depth)
                        .find(|&child| {
                            rows[child].depth == rows[index].depth + 1 && selectable(&child)
                        })
                } else {
                    std::iter::successors(self.tree.parent(node), |&parent| {
                        self.tree.parent(parent)
                    })
                    .find(|&parent| !self.tree.is_locked(parent))
                    .and_then(|parent| self.tree.row_index(self.tree.id(parent)))
                }
            }
            _ => None,
        };
        if let Some(position) = position {
            let id = self.tree.id(rows[position].node).to_owned();
            self.select_row(scene, &id, false, modifiers.shift);
            self.reveal_selected();
            ui.ctx().request_repaint();
        }
    }
}
