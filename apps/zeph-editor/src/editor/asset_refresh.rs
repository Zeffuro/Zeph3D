use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

use anyhow::{Context, Result};
use zeph_asset::AssetId;
use zeph_render::PreparedCookedRefresh;

use super::{Editor, PreviewRestart, assets::PreviewRefresh};

#[derive(Default)]
pub(super) struct Refresh {
    root: Option<PathBuf>,
    pending: BTreeSet<AssetId>,
    task: Option<Task>,
    failed: bool,
}

struct Task {
    result: Receiver<Result<PreparedCookedRefresh>>,
    superseded: bool,
}

impl Refresh {
    fn enqueue(&mut self, root: PathBuf, ids: Vec<AssetId>) {
        if self.root.as_ref() != Some(&root) {
            *self = Self {
                root: Some(root),
                ..Self::default()
            };
        }
        self.pending.extend(ids);
        self.failed = false;
        if let Some(task) = &mut self.task {
            task.superseded = true;
        }
    }

    fn start(&mut self) -> Result<()> {
        let root = self
            .root
            .clone()
            .context("Missing cooked asset directory")?;
        let ids = self.pending.clone();
        let (send, result) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("zeph-cooked-refresh".into())
            .spawn(move || {
                let _ = send.send(PreparedCookedRefresh::load(&root, ids));
            })
            .context("Start editor asset refresh")?;
        self.task = Some(Task {
            result,
            superseded: false,
        });
        Ok(())
    }
}

impl Editor {
    pub(super) fn awaiting_cooked_refresh(&self) -> bool {
        self.asset_refresh.task.is_some()
            && !self.play.active()
            && !self.session.has_active_transaction()
    }

    pub(super) fn poll_cooked_refresh(&mut self) {
        if let Some((root, ids)) = self.assets.take_reimport_notice() {
            self.asset_refresh.enqueue(root, ids);
        }
        if self.asset_refresh.pending.is_empty() || self.asset_refresh.failed {
            return;
        }
        if self.play.active() {
            self.assets.set_preview_refresh(PreviewRefresh::AfterPlay);
            return;
        }
        if self.session.has_active_transaction() {
            self.assets.set_preview_refresh(PreviewRefresh::AfterEdit);
            return;
        }
        if let Some(task) = &self.asset_refresh.task {
            let result = match task.result.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => {
                    self.assets.set_preview_refresh(PreviewRefresh::Loading);
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("Asset refresh worker closed"))
                }
            };
            let superseded = task.superseded;
            self.asset_refresh.task = None;
            if !superseded {
                match result.and_then(|prepared| self.session.apply_cooked_refresh(prepared)) {
                    Ok(changed) => {
                        self.asset_refresh.pending.clear();
                        self.assets.set_preview_refresh(PreviewRefresh::Updated);
                        if changed {
                            self.refresh_cooked_preview();
                        }
                    }
                    Err(error) => self.fail_cooked_refresh(error),
                }
                return;
            }
        }
        match self.asset_refresh.start() {
            Ok(()) => self.assets.set_preview_refresh(PreviewRefresh::Loading),
            Err(error) => self.fail_cooked_refresh(error),
        }
    }

    fn fail_cooked_refresh(&mut self, error: anyhow::Error) {
        self.asset_refresh.failed = true;
        self.assets
            .set_preview_refresh(PreviewRefresh::Failed(format!("{error:#}")));
    }

    fn refresh_cooked_preview(&mut self) {
        if let Some(preview) = &mut self.preview
            && let Err(error) = preview.invalidate_cooked_assets()
        {
            self.error = Some(format!("Reset viewport textures: {error:#}"));
        }
        self.camera_monitor.invalidate_cooked_assets();
        self.invalidate_ui_authoring();
        self.restart_preview
            .get_or_insert(PreviewRestart::PreserveTick);
        self.preview_pending = true;
    }
}
