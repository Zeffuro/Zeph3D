use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, TryRecvError},
    },
    thread,
};

use anyhow::{Context, Result, anyhow, ensure};
use eframe::{egui, egui_wgpu};
use zeph_render::editing::EditSession;
use zeph_rhi::AntiAliasing;

use super::{Document, theme};
use crate::{
    editor::{
        preferences::Preferences,
        project_settings::ProjectSettings,
        viewport::reduced_extent,
        workspace::{Layout, Panel},
    },
    preview::{PreparedPreview, SIZE, ViewportDevice},
};

pub(in crate::editor::workspace) struct ProjectOpening {
    pub document: Document,
    pub session: EditSession,
    pub preview: Option<PreparedPreview>,
}

impl From<(Document, EditSession)> for ProjectOpening {
    fn from((document, session): (Document, EditSession)) -> Self {
        Self {
            document,
            session,
            preview: None,
        }
    }
}

pub(in crate::editor::workspace) struct ProjectLoad {
    activity: ProjectActivity,
    step: Arc<Mutex<&'static str>>,
    receiver: mpsc::Receiver<Result<ProjectOpening>>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for ProjectLoad {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl ProjectLoad {
    pub(in crate::editor::workspace) fn start(
        ctx: &egui::Context,
        path: PathBuf,
        recent: bool,
        render_state: Option<&egui_wgpu::RenderState>,
    ) -> Result<Self> {
        let activity = ProjectActivity::new(path.clone());
        let step = Arc::new(Mutex::new("Checking project path"));
        let worker_step = Arc::clone(&step);
        let (sender, receiver) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let repaint = ctx.clone();
        let device = render_state.map(ViewportDevice::from);
        thread::Builder::new()
            .name("project-open".into())
            .spawn(move || {
                let result = (|| {
                    if recent {
                        check_recent_manifest(&path)?;
                    }
                    let update = |stage| {
                        *worker_step.lock().expect("load stage lock") = stage;
                        repaint.request_repaint();
                    };
                    let mut opening =
                        ProjectOpening::from(Document::load_with_progress(&path, update)?);
                    if let Some(device) = device
                        && Layout::load(opening.document.root())
                            .0
                            .panel_active(Panel::Viewport)
                        && !worker_cancelled.load(Ordering::Relaxed)
                    {
                        update("Preparing viewport");
                        opening.preview = prepare_preview(&opening, &device).ok();
                    }
                    Ok(opening)
                })();
                if sender.send(result).is_ok() {
                    repaint.request_repaint();
                }
            })
            .context("Start project loading")?;
        ctx.request_repaint();
        Ok(Self {
            activity,
            step,
            receiver,
            cancelled,
        })
    }

    pub(in crate::editor::workspace) fn show(&mut self, ui: &mut egui::Ui) {
        let step = *self.step.lock().expect("load stage lock");
        self.activity.show(ui, step);
    }

    pub(in crate::editor::workspace) fn poll(
        &self,
        ctx: &egui::Context,
    ) -> Option<Result<ProjectOpening>> {
        if !self.activity.shown(ctx) {
            return None;
        }
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(anyhow!("Project loading stopped"))),
        }
    }
}

fn prepare_preview(opening: &ProjectOpening, device: &ViewportDevice) -> Result<PreparedPreview> {
    let (preferences, _) = Preferences::load(opening.document.root());
    let values = preferences.current();
    let (aa, extent) = if values.lightweight_preview {
        (AntiAliasing::Off, reduced_extent(SIZE))
    } else {
        (
            values.viewport_anti_aliasing.parse().unwrap_or_default(),
            SIZE,
        )
    };
    let project = opening.session.project();
    let index = project.scene_index(None)?;
    let settings = ProjectSettings::default().preview_settings(project);
    PreparedPreview::prepare(device, project, index, settings, aa, extent)
}

pub(in crate::editor::workspace) fn check_recent_manifest(path: &Path) -> Result<()> {
    let metadata = std::fs::metadata(path)
        .with_context(|| format!("Inspect recent project {}", path.display()))?;
    ensure!(
        metadata.is_file(),
        "Recent project manifest is no longer a file"
    );
    Ok(())
}

pub(in crate::editor::workspace) struct ProjectActivity {
    path: PathBuf,
    shown_frame: Option<u64>,
}

impl ProjectActivity {
    pub(in crate::editor::workspace) fn new(path: PathBuf) -> Self {
        Self {
            path,
            shown_frame: None,
        }
    }

    pub(in crate::editor::workspace) fn shown(&self, ctx: &egui::Context) -> bool {
        self.shown_frame
            .is_some_and(|frame| frame != ctx.cumulative_frame_nr())
    }

    pub(in crate::editor::workspace) fn show(&mut self, ui: &mut egui::Ui, step: &str) {
        self.shown_frame
            .get_or_insert_with(|| ui.ctx().cumulative_frame_nr());
        egui::CentralPanel::default().show(ui, |ui| {
            let width = ui.available_width().min(560.0);
            let inset = (width * 0.045).clamp(4.0, 24.0).round() as i8;
            ui.add_space(((ui.available_height() - 150.0) * 0.5).max(0.0));
            ui.vertical_centered(|ui| {
                egui::Frame::new()
                    .fill(theme::chrome(ui))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(inset, 18))
                    .show(ui, |ui| {
                        ui.set_width((width - 2.0 * f32::from(inset)).max(1.0));
                        ui.set_min_height(114.0);
                        ui.vertical_centered(|ui| {
                            ui.add(egui::Spinner::new().size(22.0).color(theme::accent(ui)));
                            ui.add_space(6.0);
                            ui.label(egui::RichText::new("Zeph3D").size(25.0).strong());
                            ui.label("Opening project");
                            ui.label(step);
                            let path = self.path.display().to_string();
                            ui.add(egui::Label::new(egui::RichText::new(&path).weak()).truncate())
                                .on_hover_text(path);
                        });
                    });
            });
        });
        ui.ctx().request_repaint();
    }
}
