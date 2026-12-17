use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde_json::{Value, json};
use zeph_asset::AssetId;

use super::{BuildAction, Candidate, Completed, Editor, PluginDestination, Projects, play};

impl Projects {
    pub(in crate::editor) fn inspect(&self) -> Value {
        if let Some(build) = &self.running {
            return json!({"asset": build.asset, "status": "building", "message": "Building"});
        }
        self.completed.as_ref().map_or(Value::Null, |result| {
            json!({
                "asset": result.asset,
                "status": if result.failed { "failed" } else { "succeeded" },
                "message": result.status,
            })
        })
    }

    pub(in crate::editor) fn rebuilding_play(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|build| matches!(build.action, BuildAction::Restart(_)))
    }
}

impl Editor {
    pub(in crate::editor) fn rebuild_script_button(
        &self,
        ui: &mut egui::Ui,
        asset: &AssetId,
        selected: &mut Option<(AssetId, usize)>,
    ) -> bool {
        if let Some(build) = &self.project_rust.running {
            if &build.asset == asset {
                ui.label(format!("Building {asset}…"));
                if ui.button("Cancel Build").clicked() {
                    build.job.cancel();
                }
            }
            return false;
        }
        let target = self.rust_restart_point(asset);
        let button = ui.add_enabled(target.is_ok(), egui::Button::new("Rebuild & Restart"));
        let clicked = match target {
            Ok(_) => button
                .on_hover_text(format!(
                    "Build {asset} from saved source and restart paused at tick 0."
                ))
                .clicked(),
            Err(error) => {
                ui.weak(error.to_string());
                false
            }
        };
        if let Some(result) = &self.project_rust.completed
            && &result.asset == asset
            && result.failed
        {
            let status = egui::RichText::new(&result.status).color(ui.visuals().error_fg_color);
            ui.add(egui::Label::new(status).truncate())
                .on_hover_text(&result.status);
            for (index, diagnostic) in result.diagnostics.iter().take(3).enumerate() {
                ui.horizontal_wrapped(|ui| {
                    diagnostic.severity(ui, result.last_location == Some(index));
                    if ui.link(&diagnostic.label).clicked() {
                        *selected = Some((asset.clone(), index));
                    }
                });
                ui.add(egui::Label::new(diagnostic.message.as_ref()).truncate())
                    .on_hover_text(diagnostic.message.as_ref());
            }
            if result.diagnostics.len() > 3 {
                ui.weak("See Build Output for more.");
            }
        }
        clicked
    }

    pub(in crate::editor) fn rebuild_faulted_script(&mut self, asset: &AssetId) -> Result<()> {
        let point = self.rust_restart_point(asset)?;
        ensure!(
            !self.project_rust.attach.contains_key(asset),
            "Stop Play to finish attaching {asset}."
        );
        self.begin_rust_build(asset, BuildAction::Restart(point))
    }

    pub(super) fn publish_rust_restart(
        &mut self,
        asset: &AssetId,
        destination: PluginDestination,
        point: play::RestartPoint,
        candidate: &Candidate,
    ) -> Result<String> {
        let next = self
            .prepare_rust_restart(asset, point, &candidate.wasm)
            .context("Could not prepare the replacement scene")?;
        let root = self
            .document
            .as_ref()
            .context("Open a project first")?
            .project_root_identity();
        candidate.verify_source(root, asset)?;
        self.assets
            .install_rust_plugin(asset, destination, &candidate.wasm)?;
        self.finish_script_restart(next);
        self.status = format!("Rebuilt {asset}. Play restarted paused at tick 0.");
        Ok(self.status.clone())
    }

    pub(in crate::editor) fn rust_build_error(&mut self, asset: &AssetId, error: anyhow::Error) {
        let status = format!("Rust Script {asset}: {error:#}");
        self.note_rust_script_error(asset, &status);
        self.project_rust.completed = Some(Completed {
            asset: asset.clone(),
            status,
            failed: true,
            log: String::new(),
            diagnostics: Vec::new(),
            last_location: None,
            output_page: None,
        });
    }
}
