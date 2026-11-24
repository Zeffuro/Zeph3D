use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::editing::ComponentMigration;

use super::{Editor, document::install_copy};

pub(super) struct Dialog {
    migration: ComponentMigration,
    revision: u64,
    filename: String,
    error: Option<String>,
}

impl Editor {
    pub(super) fn component_migration_token(
        &self,
        migration: &ComponentMigration,
    ) -> Result<String> {
        let document = self
            .document
            .as_ref()
            .context("open a project manifest first")?;
        let mut hash = blake3::Hasher::new();
        hash.update(&self.session.revision().to_le_bytes());
        hash.update(blake3::hash(document.path().as_os_str().as_encoded_bytes()).as_bytes());
        hash.update(migration.manifest().unwrap_or_default());
        Ok(hash.finalize().to_hex().to_string())
    }

    pub(super) fn open_component_migration(&mut self) -> Result<()> {
        self.component_migration = Some(Dialog {
            migration: self.session.preview_component_migration()?,
            revision: self.session.revision(),
            filename: "project.migrated.json".into(),
            error: None,
        });
        Ok(())
    }

    pub(super) fn publish_component_migration(
        &mut self,
        migration: &ComponentMigration,
        revision: u64,
        output: &Path,
    ) -> Result<PathBuf> {
        self.ensure_editing()?;
        ensure!(
            self.session.revision() == revision && !self.session.has_active_transaction(),
            "the project changed; preview the migration again"
        );
        let document = self
            .document
            .as_ref()
            .context("open a project manifest first")?;
        let bytes = migration
            .manifest()
            .context("there are no component records to upgrade")?;
        let output =
            ComponentMigration::output_path(document.root(), &document.root().join(output))?;
        self.session.validate_runtime_ui_sources(document.root())?;
        document
            .check_source()
            .context("the source manifest changed; reopen the project before migrating")?;
        install_copy(&output, bytes)?;
        self.status = format!("Wrote migrated project to {}", output.display());
        Ok(output)
    }

    pub(super) fn show_component_migration(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut dialog) = self.component_migration.take() else {
            return false;
        };
        let modal = egui::Modal::new(egui::Id::new("component-migration")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("Migrate component schemas");
            egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                for step in dialog.migration.steps() {
                    ui.label(format!("{} · v{} → v{} · {} upgrades", step.component, step.from_version, step.to_version, step.upgraded()));
                    if step.upgraded() > 0 {
                        ui.weak(format!("{} scene entities, {} prefab entities, {} instance overrides, {} recipe overrides", step.scene_entities, step.prefab_entities, step.instance_overrides, step.recipe_overrides));
                    }
                    if step.package_entities_preserved > 0 {
                        ui.label(format!("{} package-owned records stay at v{}", step.package_entities_preserved, step.from_version));
                    }
                }
            });
            let has_changes = dialog.migration.manifest().is_some();
            if has_changes {
                ui.label("Save the upgraded copy in the current project directory.");
                ui.text_edit_singleline(&mut dialog.filename);
            } else {
                ui.label("No editable component records need upgrading.");
            }
            let current = self.session.revision() == dialog.revision;
            if !current {
                ui.colored_label(ui.visuals().error_fg_color, "The project changed. Open a new preview.");
            }
            if let Some(error) = &dialog.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| (
                ui.add_enabled(has_changes && current && !dialog.filename.trim().is_empty(), egui::Button::new("Write migrated copy")).clicked(),
                ui.button("Close").clicked(),
            )).inner
        });
        let (save, close) = modal.inner;
        if close || modal.should_close() {
            return true;
        }
        if save {
            match self.publish_component_migration(
                &dialog.migration,
                dialog.revision,
                Path::new(&dialog.filename),
            ) {
                Ok(_) => return true,
                Err(error) => dialog.error = Some(format!("{error:#}")),
            }
        }
        self.component_migration = Some(dialog);
        true
    }
}
