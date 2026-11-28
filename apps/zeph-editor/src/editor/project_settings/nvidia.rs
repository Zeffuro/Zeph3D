use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use zeph_render::{Project, editing::EditCommand, settings::Upscaling};
use zeph_streamline::{self as sl, Configuration, Progress, Source};

#[derive(Default)]
pub(super) struct Setup {
    archive: String,
    authorized: bool,
    job: Option<Job>,
    status: String,
    error: bool,
}

struct Job {
    progress: mpsc::Receiver<Message>,
    cancel: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

enum Message {
    Progress(Progress),
    Done(Result<String>),
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Setup {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        editable: bool,
    ) -> Option<EditCommand> {
        self.poll();
        let platform = cfg!(all(windows, target_arch = "x86_64"));
        let mut enabled = project.nvidia().is_some();
        let mut config = project.nvidia().unwrap_or_default();
        ui.label("DLSS works in perspective HDR scenes on Direct3D 12 and Vulkan. Choose a quality tier, render scale, and model in Player. Reflex and Frame Generation use Direct3D 12.");
        ui.add_enabled_ui(editable && self.job.is_none(), |ui| {
            ui.checkbox(&mut enabled, "Enable NVIDIA features for this title");
            ui.add_enabled_ui(enabled, |ui| {
                ui.checkbox(
                    &mut config.frame_generation,
                    "Include Frame Generation support",
                );
                ui.horizontal(|ui| {
                    let mut id = config.application_id.unwrap_or(0);
                    ui.label("NVIDIA application ID");
                    if ui.add(egui::DragValue::new(&mut id)).changed() {
                        config.application_id = (id != 0).then_some(id);
                    }
                    ui.weak("Optional, assigned by NVIDIA. Leave 0 to use custom-engine identity.");
                });
            });
        });
        if let Some(id) = project.project_id() {
            ui.horizontal(|ui| {
                ui.label("Project ID");
                ui.monospace(id.to_string());
            });
        }
        let nvidia = enabled.then_some(config);
        let command = (nvidia != project.nvidia()).then(|| EditCommand::SetNvidiaSettings {
            project_id: project.project_id().unwrap_or_else(sl::Uuid::new_v4),
            configuration: nvidia,
        });
        let defaults = project.default_settings();
        let quality = defaults.upscaling == Some(Upscaling::DlssQuality);
        let choose_quality = ui
            .add_enabled(
                enabled && editable && !quality,
                egui::Button::new("Use DLSS Quality by default"),
            )
            .clicked();
        if quality {
            ui.weak("Player default is DLSS Quality.");
        }
        ui.separator();
        ui.collapsing("Set up NVIDIA DLSS", |ui| {
            self.acquisition(ui, config, platform && editable && enabled);
        });
        command.or_else(|| {
            choose_quality.then(|| EditCommand::SetProjectSettings {
                settings: zeph_render::settings::SettingsPatch {
                    upscaling: Some(Upscaling::DlssQuality),
                    ..*defaults
                },
            })
        })
    }

    fn acquisition(&mut self, ui: &mut egui::Ui, config: Configuration, enabled: bool) {
        ui.label(format!(
            "NVIDIA Streamline {}, Windows x64, 263.2 MiB download",
            sl::VERSION
        ));
        ui.horizontal_wrapped(|ui| {
            ui.hyperlink_to("Official NVIDIA release", sl::RELEASE_URL);
            ui.hyperlink_to("Streamline license", sl::FRAMEWORK_TERMS);
            ui.hyperlink_to("RTX SDK terms", sl::RTX_TERMS);
            ui.hyperlink_to("Reflex terms", sl::REFLEX_TERMS);
        });
        let cache = sl::cache_root();
        if let Ok(cache) = &cache {
            let destination = sl::destination(cache);
            ui.weak(format!("Destination {}", destination.display()));
            if sl::maybe_runtime(&destination, true, config.frame_generation) {
                ui.label("Runtime files are present. External Run verifies them before launch.");
                if !sl::bridge_supports_vulkan(&destination.join(sl::BRIDGE_NAME)) {
                    ui.weak("Run setup with the current Zeph3D bridge to enable Vulkan DLSS.");
                } else if !sl::bridge_supports_dlss_options(
                    &destination.join(sl::BRIDGE_NAME),
                    false,
                ) {
                    ui.weak("Run setup with the current Zeph3D bridge for more DLSS tiers, render scale and model presets.");
                }
            } else {
                ui.label("Setup is needed for the selected NVIDIA features.");
            }
        } else {
            ui.weak("Setup is available in the Windows x64 editor.");
        }
        ui.label("Acquire developer files only where authorized by your studio and NVIDIA's terms. Public Zeph3D tool downloads omit the NVIDIA files.");
        if self.job.is_some() {
            let job = self.job.as_ref().unwrap();
            if ui.button("Cancel").clicked() {
                job.cancel.store(true, Relaxed);
            }
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        } else {
            ui.add_enabled_ui(enabled && cache.is_ok(), |ui| {
                ui.checkbox(
                    &mut self.authorized,
                    "I reviewed the terms and am authorized to acquire this SDK",
                );
                if ui.rect_contains_pointer(ui.max_rect()) {
                    ui.input(|input| {
                        if let Some(path) = input
                            .raw
                            .dropped_files
                            .iter()
                            .find_map(|file| file.path.as_ref())
                            && path
                                .extension()
                                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                        {
                            self.archive = path.to_string_lossy().into_owned();
                        }
                    });
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.archive)
                        .hint_text("Drop or enter the path to the official ZIP"),
                );
                let source = if ui
                    .add_enabled(self.authorized, egui::Button::new("Download from NVIDIA"))
                    .clicked()
                {
                    Some(None)
                } else if ui
                    .add_enabled(
                        self.authorized && !self.archive.trim().is_empty(),
                        egui::Button::new("Import official ZIP"),
                    )
                    .clicked()
                {
                    Some(Some(PathBuf::from(self.archive.trim().trim_matches('"'))))
                } else {
                    None
                };
                if let Some(source) = source {
                    match cache.and_then(|cache| self.start(cache, config, source)) {
                        Ok(()) => {
                            self.status = "Preparing setup…".into();
                            self.error = false;
                            ui.ctx().request_repaint();
                        }
                        Err(error) => {
                            self.status = format!("{error:#}");
                            self.error = true;
                        }
                    }
                }
            });
        }
        if !self.status.is_empty() {
            if self.error {
                ui.colored_label(ui.visuals().error_fg_color, &self.status);
            } else {
                ui.label(&self.status);
            }
        }
    }

    fn start(
        &mut self,
        cache: PathBuf,
        config: Configuration,
        archive: Option<PathBuf>,
    ) -> Result<()> {
        let bridge = std::env::current_exe()?.with_file_name(sl::BRIDGE_NAME);
        let (send, progress) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let authorized = self.authorized;
        let thread = std::thread::Builder::new()
            .name("zeph-dlss-setup".into())
            .spawn(move || {
                let source = archive.as_deref().map_or(Source::Download, Source::Archive);
                let result = sl::install(&cache, config, source, &bridge, authorized, |progress| {
                    ensure!(!worker_cancel.load(Relaxed), "DLSS setup cancelled");
                    send.send(Message::Progress(progress))
                        .context("DLSS setup view closed")
                })
                .map(|install| {
                    let verb = if install.reused {
                        "Reused"
                    } else {
                        "Installed"
                    };
                    format!("{verb} verified Streamline {}", sl::VERSION)
                });
                let _ = send.send(Message::Done(result));
            })?;
        self.job = Some(Job {
            progress,
            cancel,
            thread: Some(thread),
        });
        Ok(())
    }

    fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        while let Ok(message) = job.progress.try_recv() {
            match message {
                Message::Progress(progress) => {
                    self.status = match progress {
                        Progress::VerifyExisting => "Checking the installed runtime…".into(),
                        Progress::Download(bytes) => format!(
                            "Downloading {:.1} of 263.2 MiB…",
                            bytes as f64 / 1_048_576.0
                        ),
                        Progress::VerifyArchive => "Verifying NVIDIA's ZIP…".into(),
                        Progress::Extract(name) => format!("Verifying and staging {name}…"),
                        Progress::Commit => "Installing the verified runtime…".into(),
                    };
                }
                Message::Done(result) => {
                    self.job = None;
                    self.error = result.is_err();
                    self.status = result.unwrap_or_else(|error| format!("{error:#}"));
                    return;
                }
            }
        }
    }
}
