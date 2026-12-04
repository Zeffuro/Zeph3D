use anyhow::{Context, Result, ensure};
use zeph_render::{
    components::{ComponentValue, LUAU_SCRIPT_ID},
    editing::{EditCommand, EntityPropertyEdit},
};

use super::{
    Editor, PreviewRestart,
    entities::{DragUpdate, InspectorEdit, InspectorMode},
    scene_entities,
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
            Some(InspectorEdit::BindClips(source)) if !self.inspector_drag => {
                if let Err(error) = self.start_clip_binding(&source, None) {
                    self.error = Some(format!("Add clips: {error:#}"));
                }
            }
            Some(InspectorEdit::RetargetClip { source, recipe }) if !self.inspector_drag => {
                if let Err(error) = self.start_clip_binding(source.as_str(), Some(recipe)) {
                    self.error = Some(format!("Retarget clip: {error:#}"));
                }
            }
            Some(InspectorEdit::Apply(command)) if !self.inspector_drag => self.execute(command),
            Some(InspectorEdit::FitMotorCapsule { actor, visual }) if !self.inspector_drag => {
                if let Err(error) = self.fit_motor_capsule(actor, &visual) {
                    self.error = Some(format!("Fit Capsule to Visual: {error:#}"));
                }
            }
            Some(InspectorEdit::ApplyVisuals(commands)) if !self.inspector_drag => {
                if let Err(error) = self.apply_entity_edit_batch(commands, None) {
                    self.error = Some(format!("Inspector: {error:#}"));
                }
            }
            Some(InspectorEdit::CreateScript { name }) if !self.inspector_drag => {
                if let Err(error) = self.create_entity_script(&name) {
                    self.error = Some(format!("Create Script: {error:#}"));
                }
            }
            Some(InspectorEdit::CreateRustScript { name, create }) if !self.inspector_drag => {
                #[cfg(feature = "wasm")]
                if let Err(error) = self.create_entity_rust_script(&name, create) {
                    self.error = Some(format!("Create Rust Script: {error:#}"));
                }
                #[cfg(not(feature = "wasm"))]
                {
                    let _ = (name, create);
                    self.error =
                        Some("Rust Script authoring requires Wasm support in the editor".into());
                }
            }
            Some(InspectorEdit::EditScript(id)) if !self.inspector_drag => {
                match self.script_editor.open(&self.assets, id) {
                    Ok(()) => self.error = None,
                    Err(error) => self.error = Some(format!("Edit Script — {error:#}")),
                }
            }
            Some(InspectorEdit::OpenScript(id)) if !self.inspector_drag => {
                match self.assets.open_script(&id) {
                    Ok(()) => self.error = None,
                    Err(error) => self.error = Some(format!("Open Script: {error:#}")),
                }
            }
            _ => self.cancel_inspector_gesture(),
        }
    }

    fn create_entity_script(&mut self, name: &str) -> Result<()> {
        self.ensure_editing()?;
        ensure!(self.document.is_some(), "Open a project first");
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        ensure!(
            self.entities.selection_count() == 1,
            "Select a single entity"
        );
        let id = self.entities.selected().context("Select a single entity")?;
        let scene =
            scene_entities(&self.session, &self.selected).context("Open an entity scene")?;
        let component = scene
            .entities
            .iter()
            .find(|entity| entity.id == id)
            .and_then(|entity| entity.components.get(LUAU_SCRIPT_ID))
            .and_then(|record| record.descriptor())
            .context("Add a Luau Script component first")?;
        let asset = self.assets.create_script(name)?;
        self.apply_edit(EditCommand::SetEntityProperty {
            scene: self.selected.clone(),
            entities: vec![id.to_owned()],
            property: EntityPropertyEdit::Component {
                component: component.id.to_owned(),
                property: "source".to_owned(),
                value: Some(ComponentValue::Reference(asset.to_string())),
            },
        })
        .with_context(|| format!("Created {asset}, but could not attach it"))?;
        self.status = format!("Created and attached {asset}");
        Ok(())
    }

    pub(super) fn apply_entity_edit_batch(
        &mut self,
        commands: impl IntoIterator<Item = EditCommand>,
        preferred: Option<&str>,
    ) -> Result<()> {
        self.ensure_editing()?;
        self.session.begin_transaction()?;
        if let Err(error) = self.session.preview_transaction(commands) {
            self.session.cancel_transaction()?;
            return Err(error);
        }
        if self.session.commit_transaction()? {
            self.refresh_entities(preferred);
            self.invalidate_inspector_preview();
            self.clear_recipe_preview();
            self.recipe_packages.clear_preview();
            self.status = format!("Edited {}", self.selected);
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
        self.cancel_terrain_stroke();
    }

    fn invalidate_inspector_preview(&mut self) {
        self.restart_preview
            .get_or_insert(PreviewRestart::PreserveTick);
        self.preview_pending = true;
    }
}
