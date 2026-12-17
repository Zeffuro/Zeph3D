use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{
    components::{ComponentRecord, ComponentValue, LUAU_SCRIPT_ID, WASM_SCRIPT_ID},
    editing::{EditCommand, EntityPropertyEdit},
};

use super::{
    Editor,
    assets::PluginDestination,
    play,
    profiler::{LogLocation, LogTarget},
    scene_entities,
};

mod build;
mod output;
mod recovery;
pub(super) mod sources;
mod standalone;
#[cfg(test)]
mod tests;

pub(super) use build::Diagnostic;
use build::{BuildJob, Candidate, ModuleName, require_source, scaffold};

pub(super) const SCRIPT_TEMPLATE: &str = build::SOURCE;

#[derive(Default)]
pub(super) struct Projects {
    state_directory: Option<PathBuf>,
    attach: HashMap<AssetId, Attachment>,
    running: Option<Build>,
    completed: Option<Completed>,
}

struct Attachment {
    scene: String,
    entity: String,
    previous_source: ComponentValue,
}

struct Build {
    job: BuildJob,
    asset: AssetId,
    destination: PluginDestination,
    action: BuildAction,
}

enum BuildAction {
    Compile,
    Play(String),
    Restart(play::RestartPoint),
}

struct Completed {
    asset: AssetId,
    status: String,
    failed: bool,
    log: String,
    diagnostics: Vec<Diagnostic>,
    last_location: Option<usize>,
    output_page: Option<usize>,
}

fn module_name(id: &AssetId) -> Result<ModuleName> {
    ModuleName::parse(
        id.as_str()
            .strip_prefix("plugin/")
            .context("Select a Rust script")?,
    )
}

pub(super) fn source_path(root: &Path, id: &AssetId) -> Result<PathBuf> {
    require_source(root, &module_name(id)?)
}

impl Editor {
    pub(super) fn rust_build_running(&self) -> bool {
        self.project_rust.running.is_some()
    }

    pub(super) fn set_rust_state_directory(&mut self, path: Option<PathBuf>) {
        self.project_rust.state_directory = path;
    }

    fn rust_component(&self, scene: &str, entity: &str) -> Option<&ComponentRecord> {
        let record = scene_entities(&self.session, scene)?
            .entities
            .iter()
            .find(|candidate| candidate.id == entity)?
            .components
            .get(WASM_SCRIPT_ID)?;
        record.descriptor()?;
        Some(record)
    }

    pub(super) fn create_entity_rust_script(&mut self, name: &str, create: bool) -> Result<()> {
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        ensure!(
            self.entities.selection_count() == 1,
            "Select a single entity"
        );
        let entity = self.entities.selected().context("Select a single entity")?;
        let record = self
            .rust_component(&self.selected, entity)
            .context("Add a Rust Script component first")?;
        self.ensure_rust_attachment_allowed(&self.selected, entity, record)?;
        let source = record.field(
            record
                .field_descriptor("source")
                .context("Rust Script source")?,
        );
        let entity = entity.to_owned();
        let asset = self.open_project_rust_script(name, create)?;
        self.project_rust.attach.insert(
            asset,
            Attachment {
                scene: self.selected.clone(),
                entity,
                previous_source: source,
            },
        );
        self.error = None;
        Ok(())
    }

    pub(super) fn rust_build_actions(&mut self, ui: &mut egui::Ui, asset: &AssetId) -> bool {
        let enabled = !self.play.active()
            && !self.session.has_active_transaction()
            && self.project_rust.running.is_none();
        let build = ui
            .add_enabled(enabled, egui::Button::new("Build"))
            .on_hover_text("Save this crate’s open files and compile it with local Cargo.")
            .clicked();
        let play = ui
            .add_enabled(enabled, egui::Button::new("Build & Play"))
            .on_hover_text("Build the script and start the current scene.")
            .clicked();
        if build || play {
            if let Err(error) = self.start_rust_build(asset, play) {
                self.rust_build_error(asset, error);
            }
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
        let running = self.project_rust.running.as_ref();
        let cancel = ui
            .add_enabled(running.is_some(), egui::Button::new("Cancel Build"))
            .clicked();
        if cancel && let Some(build) = running {
            build.job.cancel();
        }
        build || play || cancel
    }

    pub(super) fn rust_build_status(&mut self, ui: &mut egui::Ui, asset: &AssetId, path: &str) {
        let building = self
            .project_rust
            .running
            .as_ref()
            .is_some_and(|job| &job.asset == asset);
        self.rust_build_footer(ui, asset, path, building);
    }

    fn rust_build_footer(
        &mut self,
        ui: &mut egui::Ui,
        asset: &AssetId,
        path: &str,
        building: bool,
    ) {
        let mut completed = self
            .project_rust
            .completed
            .as_mut()
            .filter(|result| &result.asset == asset);
        let mut selected = None;
        ui.horizontal(|ui| {
            let button = ui.add_enabled(
                completed.is_some() || building,
                egui::Button::new("Build Output"),
            );
            if completed.is_some() || building {
                let width = ui
                    .available_width()
                    .clamp(180.0, 490.0)
                    .min((ui.ctx().content_rect().width() - 16.0).max(0.0));
                egui::Popup::from_toggle_button_response(&button)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .align(egui::RectAlign::TOP_START)
                    .width(width)
                    .show(|ui| {
                        // A pending build may have left the popup sized to a single line.
                        ui.set_width(width);
                        ui.set_max_height(ui.ctx().content_rect().height().min(300.0));
                        if let Some(result) = completed.as_deref_mut() {
                            selected = result.output(ui, button.clicked());
                        } else {
                            ui.label(format!("Building {asset}…"));
                        }
                    });
            }
            if let Some(result) = completed.as_deref()
                && let Some(index) = result.location_controls(ui)
            {
                selected = Some(index);
            }
            if let Some(running) = &self.project_rust.running {
                ui.spinner();
                ui.add(egui::Label::new(format!("Building {}", running.asset)).truncate());
            } else if let Some(result) = completed {
                let mut status = egui::RichText::new(&result.status);
                if result.failed {
                    status = status.color(ui.visuals().error_fg_color);
                }
                ui.add(egui::Label::new(status).truncate())
                    .on_hover_text(&result.status);
            } else if let Some(attach) = self.project_rust.attach.get(asset) {
                ui.add(
                    egui::Label::new(format!("Attach to {} on build", attach.entity)).truncate(),
                );
            }
            ui.add(egui::Label::new(egui::RichText::new(path).weak()).truncate())
                .on_hover_text(path);
        });
        if let Some(index) = selected {
            self.open_rust_build_location(asset, index);
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn open_rust_build_location(&mut self, asset: &AssetId, index: usize) {
        const PREFIX: &str = "Build Output: ";
        let Some(result) = self
            .project_rust
            .completed
            .as_mut()
            .filter(|r| r.asset == *asset)
        else {
            return;
        };
        let Some(diagnostic) = result.diagnostics.get(index) else {
            return;
        };
        match self
            .script_editor
            .open_rust_diagnostic(&self.assets, asset.clone(), diagnostic)
        {
            Ok(()) => {
                result.last_location = Some(index);
                if self.error.as_deref().is_some_and(|s| s.starts_with(PREFIX)) {
                    self.error = None;
                }
            }
            Err(error) => self.error = Some(format!("{PREFIX}{error:#}")),
        }
    }

    pub(super) fn start_rust_build(&mut self, asset: &AssetId, play: bool) -> Result<()> {
        self.ensure_editing()?;
        let action = if play {
            BuildAction::Play(self.selected.clone())
        } else {
            BuildAction::Compile
        };
        self.begin_rust_build(asset, action)
    }

    fn begin_rust_build(&mut self, asset: &AssetId, action: BuildAction) -> Result<()> {
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        ensure!(
            self.project_rust.running.is_none(),
            "A Rust build is already running"
        );
        self.rust_attachment_edit(asset)?;
        let root = self
            .document
            .as_ref()
            .context("Open a project first")?
            .project_root_identity();
        let state = self
            .project_rust
            .state_directory
            .clone()
            .or_else(super::default_state_directory)
            .context("The editor state directory is unavailable")?;
        let destination = self.assets.rust_plugin_destination(asset)?;
        if !matches!(action, BuildAction::Restart(_)) {
            self.script_editor
                .save_crate(&mut self.assets, &mut self.session, asset)?;
        }
        let job = BuildJob::start(
            root,
            &state,
            module_name(asset)?,
            self.extensions.current().rust_incremental,
        )?;
        self.project_rust.completed = None;
        self.project_rust.running = Some(Build {
            job,
            asset: asset.clone(),
            destination,
            action,
        });
        Ok(())
    }

    pub(super) fn poll_rust_build(&mut self, ctx: &egui::Context) -> bool {
        let Some(build) = &self.project_rust.running else {
            return false;
        };
        let Some(report) = build.job.poll() else {
            ctx.request_repaint_after(Duration::from_millis(50));
            return false;
        };
        let build = self.project_rust.running.take().expect("active Rust build");
        let return_to_viewport =
            !self.play.active() || matches!(build.action, BuildAction::Restart(_));
        let asset = build.asset.clone();
        let result = report
            .result
            .and_then(|candidate| self.publish_rust_build(build, &candidate));
        let (status, failed) = match result {
            Ok(status) => (status, false),
            Err(error) => {
                let message = format!("Rust Script {asset}: {error:#}");
                self.note_rust_script_error(&asset, &message);
                (message, true)
            }
        };
        self.project_rust.completed = Some(Completed {
            asset,
            status,
            failed,
            log: report.log,
            diagnostics: report.diagnostics,
            last_location: None,
            output_page: None,
        });
        ctx.request_repaint();
        return_to_viewport && !failed && self.play.active()
    }

    fn note_rust_script_error(&mut self, asset: &AssetId, message: &str) {
        let entity = self
            .project_rust
            .attach
            .get(asset)
            .map(|target| LogLocation {
                scene: target.scene.clone(),
                entity: target.entity.clone(),
            })
            .or_else(|| {
                let entity = self.entities.selected()?;
                let source = self
                    .rust_component(&self.selected, entity)?
                    .fields()
                    .get("source")?
                    .as_str()?;
                (source == asset.as_str()).then(|| LogLocation {
                    scene: self.selected.clone(),
                    entity: entity.to_owned(),
                })
            });
        self.profiler.note_linked_error(
            message,
            entity
                .map(LogTarget::Entity)
                .into_iter()
                .chain([LogTarget::Script(asset.clone())]),
        );
    }

    fn publish_rust_build(&mut self, build: Build, candidate: &Candidate) -> Result<String> {
        zeph_render::validate_entity_wasm(&candidate.wasm)?;
        let Build {
            asset,
            destination,
            action,
            ..
        } = build;
        let attach = self.rust_attachment_edit(&asset)?;
        let root = self
            .document
            .as_ref()
            .context("Open a project first")?
            .project_root_identity();
        candidate.verify_source(root, &asset)?;
        if let BuildAction::Restart(point) = action {
            return self.publish_rust_restart(&asset, destination, point, candidate);
        }
        self.assets
            .install_rust_plugin(&asset, destination, &candidate.wasm)?;
        if let Some(attach) = attach {
            self.apply_edit(attach)?;
            self.project_rust.attach.remove(&asset);
        }
        if let BuildAction::Play(scene) = action {
            if scene != self.selected || self.play.active() {
                return Ok(format!("Built {asset}. Start Play when ready."));
            }
            self.change_play(play::Command::Start)?;
        }
        Ok(format!("Built {asset}"))
    }

    fn rust_attachment_edit(&self, asset: &AssetId) -> Result<Option<EditCommand>> {
        let Some(target) = self.project_rust.attach.get(asset) else {
            return Ok(None);
        };
        self.ensure_editing()?;
        ensure!(
            !self.session.has_active_transaction(),
            "Finish or cancel the current edit first"
        );
        let record = self
            .rust_component(&target.scene, &target.entity)
            .context("The original Rust Script component was removed")?;
        ensure!(
            record.field(
                record
                    .field_descriptor("source")
                    .context("Rust Script source")?
            ) == target.previous_source,
            "The original component now points to a different script"
        );
        self.ensure_rust_attachment_allowed(&target.scene, &target.entity, record)?;
        Ok(Some(EditCommand::SetEntityProperty {
            scene: target.scene.clone(),
            entities: vec![target.entity.clone()],
            property: EntityPropertyEdit::Component {
                component: WASM_SCRIPT_ID.to_owned(),
                property: "source".to_owned(),
                value: Some(ComponentValue::Reference(asset.to_string())),
            },
        }))
    }

    fn ensure_rust_attachment_allowed(
        &self,
        scene: &str,
        id: &str,
        rust: &ComponentRecord,
    ) -> Result<()> {
        let luau = scene_entities(&self.session, scene)
            .and_then(|scene| scene.entities.iter().find(|entity| entity.id == id))
            .and_then(|entity| entity.components.get(LUAU_SCRIPT_ID));
        let value = |record: &ComponentRecord, key| {
            record
                .field_descriptor(key)
                .map(|field| record.field(field))
        };
        let active_luau = luau.is_some_and(|record| {
            matches!(value(record, "source"), Some(ComponentValue::Reference(_)))
                && value(record, "enabled") == Some(ComponentValue::Bool(true))
        });
        ensure!(
            value(rust, "enabled") != Some(ComponentValue::Bool(true)) || !active_luau,
            "{id} already runs a Luau Script. Disable that attachment or use Rust on another entity."
        );
        Ok(())
    }
}
