use std::{path::PathBuf, time::Duration};

use anyhow::{Context, Result, ensure};
use eframe::egui;

use super::{EditorApp, ExportAction};
use crate::editor::exporter::{BatchRequest, Request};

impl EditorApp {
    pub(in crate::editor) fn start_export(&mut self, request: Request) -> Result<()> {
        let (source, manifest, revision) = self.export_source()?;
        self.exporter.start(source, manifest, revision, request)
    }

    fn start_export_batch(&mut self, request: BatchRequest) -> Result<()> {
        let (source, manifest, revision) = self.export_source()?;
        self.exporter
            .start_batch(source, manifest, revision, request)
    }

    fn export_source(&self) -> Result<(PathBuf, Vec<u8>, u64)> {
        ensure!(
            !self.close_after_export && !self.confirm_close,
            "Finish closing the editor before starting an export"
        );
        ensure!(!self.exporter.is_busy(), "An export job is already running");
        ensure!(
            !self.editor.session.has_active_transaction(),
            "Finish or cancel the current edit before exporting"
        );
        let document = self
            .editor
            .document
            .as_ref()
            .context("No document is open")?;
        self.editor
            .session
            .validate_runtime_ui_sources(document.root())?;
        Ok((
            document.path().to_path_buf(),
            self.editor.session.manifest_json()?,
            self.editor.session.revision(),
        ))
    }

    pub(super) fn poll_export(&mut self, ctx: &egui::Context) {
        let player_was_running = self.exporter.player_running();
        self.exporter.poll();
        self.exporter.poll_package_launch(
            self.package_launch_available()
                && !ctx.input(|input| input.viewport().close_requested()),
        );
        if player_was_running
            && !self.exporter.player_running()
            && let Some(error) = self.exporter.source_player_error()
        {
            self.editor.error = Some(error.to_owned());
            ctx.request_repaint();
        }
        if self.exporter.is_busy() || self.exporter.checking_package() {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else if std::mem::take(&mut self.close_after_export) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if self.exporter.player_running() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn package_launch_available(&self) -> bool {
        !self.confirm_close
            && !self.close_after_export
            && !self.allow_close
            && !self.return_to_projects
            && self.document_dialog.is_none()
            && self.document_open.is_none()
    }

    pub(super) fn dispatch_export_action(&mut self, action: ExportAction) {
        let result = match action {
            ExportAction::Start(request) => self.start_export(request),
            ExportAction::StartBatch(request) => self.start_export_batch(request),
            ExportAction::EditPreset(edit) => self.editor.extensions.edit_export_presets(edit),
            ExportAction::Cancel => {
                self.exporter.cancel();
                Ok(())
            }
            #[cfg(windows)]
            ExportAction::BrowseOutput => self
                .editor
                .document
                .as_ref()
                .context("No document is open")
                .and_then(|document| self.exporter.browse_output(document.root())),
            ExportAction::OpenPackageFolder => self.exporter.open_package_folder(),
            ExportAction::OpenOutput(path) => crate::platform::open_document(&path),
            ExportAction::OpenBranding => self.open_tool(super::Panel::ProjectSettings).map(|()| {
                self.editor.show_project_branding();
            }),
            ExportAction::Launch(_) if !self.package_launch_available() => Err(anyhow::anyhow!(
                "Finish the editor dialog before running a package"
            )),
            ExportAction::Launch(request) => self.exporter.start_package_launch(request),
            ExportAction::StopPlayer => {
                self.exporter.stop_player();
                Ok(())
            }
        };
        if let Err(error) = result {
            self.exporter.record_error(error);
        }
    }
}
