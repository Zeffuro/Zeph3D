use std::sync::mpsc::{self, TryRecvError};

use anyhow::{Context, Result, anyhow};
use eframe::egui;
use serde_json::value::RawValue;

use super::store::{PreparedSnapshot, Snapshot};

pub(super) struct PendingSnapshot {
    pub(super) revision: u64,
    pub(super) receiver: mpsc::Receiver<Result<PreparedSnapshot>>,
}

impl PendingSnapshot {
    pub(super) fn start(
        revision: u64,
        snapshot: Snapshot<Box<RawValue>>,
        ctx: &egui::Context,
    ) -> Result<Self> {
        let (sender, receiver) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("editor-recovery".into())
            .spawn(move || {
                if sender.send(snapshot.prepare()).is_ok() {
                    ctx.request_repaint();
                }
            })
            .context("Start recovery preparation")?;
        Ok(Self { revision, receiver })
    }

    pub(super) fn poll(&self) -> Option<(u64, Result<PreparedSnapshot>)> {
        let result = match self.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(anyhow!("Recovery preparation stopped")),
        };
        Some((self.revision, result))
    }
}
