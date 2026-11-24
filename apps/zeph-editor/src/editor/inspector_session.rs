use anyhow::Result;
use zeph_render::editing::EditCommand;

use super::{
    Editor, PreviewRestart,
    entities::{DragUpdate, InspectorEdit, InspectorMode},
};

#[cfg(test)]
mod tests;

impl Editor {
    pub(super) fn inspector_mode(&self) -> InspectorMode {
        if self.inspector_drag {
            InspectorMode::DragPreview
        } else if self.session.has_active_transaction() {
            InspectorMode::ExternalPreview
        } else {
            InspectorMode::Idle
        }
    }

    pub(super) fn update_inspector(&mut self, edit: Option<InspectorEdit>) {
        match edit {
            Some(InspectorEdit::Drag { update, released }) => {
                if let Err(error) = self.preview_inspector_drag(update, released) {
                    self.cancel_inspector_gesture();
                    self.error = Some(format!("Inspector: {error:#}"));
                }
            }
            Some(InspectorEdit::Apply(command)) if !self.inspector_drag => self.execute(command),
            Some(InspectorEdit::ApplyVisuals(commands)) if !self.inspector_drag => {
                if let Err(error) = self.apply_inspector_visuals(commands) {
                    self.error = Some(format!("Inspector: {error:#}"));
                }
            }
            _ => self.cancel_inspector_gesture(),
        }
    }

    fn apply_inspector_visuals(&mut self, commands: Vec<EditCommand>) -> Result<()> {
        self.ensure_editing()?;
        self.session.begin_transaction()?;
        if let Err(error) = self.session.preview_transaction(commands) {
            self.session.cancel_transaction()?;
            return Err(error);
        }
        if self.session.commit_transaction()? {
            self.refresh_entities(None);
            self.invalidate_inspector_preview();
            self.clear_recipe_preview();
            self.recipe_packages.clear_preview();
            self.status = format!("{} · edit applied", self.selected);
            self.error = None;
        }
        Ok(())
    }

    fn preview_inspector_drag(&mut self, update: DragUpdate, released: bool) -> Result<()> {
        match update {
            DragUpdate::Preview(property) => {
                if !self.inspector_drag {
                    self.ensure_editing()?;
                    self.session.begin_transaction()?;
                    self.inspector_drag = true;
                    self.clear_recipe_preview();
                }
                self.session
                    .preview_transaction([EditCommand::SetEntityProperty {
                        scene: self.selected.clone(),
                        entities: self.entities.selected_ids().map(str::to_owned).collect(),
                        property,
                    }])?;
                self.invalidate_inspector_preview();
            }
            DragUpdate::Restore if self.inspector_drag => {
                self.session.preview_transaction([])?;
                self.invalidate_inspector_preview();
            }
            DragUpdate::Unchanged | DragUpdate::Restore => {}
        }
        if released && self.inspector_drag {
            let changed = self.session.commit_transaction()?;
            self.inspector_drag = false;
            self.refresh_entities(None);
            if changed {
                self.recipe_packages.clear_preview();
                self.status = "Edited selected property".to_owned();
                self.error = None;
            }
        }
        Ok(())
    }

    pub(super) fn cancel_inspector_gesture(&mut self) {
        self.entities.cancel_inspector_drag();
        if !std::mem::take(&mut self.inspector_drag) {
            return;
        }
        match self.session.cancel_transaction() {
            Ok(()) => {
                self.invalidate_inspector_preview();
                self.refresh_entities(None);
                self.status = "Inspector edit canceled".to_owned();
            }
            Err(error) => self.error = Some(format!("Inspector: {error:#}")),
        }
    }

    pub(super) fn cancel_gesture(&mut self) {
        self.cancel_inspector_gesture();
        self.cancel_viewport_gesture();
    }

    fn invalidate_inspector_preview(&mut self) {
        self.restart_preview
            .get_or_insert(PreviewRestart::PreserveTick);
        self.preview_pending = true;
    }
}
