use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread::{Builder, JoinHandle},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use zeph_rhi::{OwnedTextureUpload, TextureHandle};

use crate::{render::RenderDevice, texture::PendingTextureBinding};

#[derive(Default)]
pub(super) struct TextureUploads {
    submission: Arc<Mutex<()>>,
    worker: Option<JoinHandle<Result<PendingTextureBinding>>>,
    pending: Option<PendingTextureBinding>,
}

impl Drop for TextureUploads {
    fn drop(&mut self) {
        let _ = self.join_worker();
    }
}

impl TextureUploads {
    pub(super) fn begin(
        &mut self,
        render: &RenderDevice,
        upload: OwnedTextureUpload,
    ) -> Result<()> {
        ensure!(
            self.worker.is_none() && self.pending.is_none(),
            "a wgpu texture upload is already pending"
        );
        render.check_device()?;
        ensure!(
            render.supports_texture_format(upload.format),
            "wgpu adapter {} cannot sample {:?} textures",
            render.adapter_name,
            upload.format
        );
        let uploader = render.textures.uploader(&render.device, &render.queue);
        let submission = self.submission.clone();
        self.worker = Some(
            Builder::new()
                .name("wgpu texture upload".into())
                .spawn(move || {
                    let _submission = submission.lock().unwrap_or_else(PoisonError::into_inner);
                    uploader.submit(upload)
                })
                .context("start wgpu texture upload worker")?,
        );
        Ok(())
    }

    pub(super) fn poll(&mut self, render: &mut RenderDevice) -> Result<Option<TextureHandle>> {
        render.check_device()?;
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
        {
            return Ok(None);
        }
        self.join_worker()?;
        let Some(pending) = &self.pending else {
            return Ok(None);
        };
        if !pending.is_ready() {
            render
                .device
                .poll(wgpu::PollType::Poll)
                .context("polling wgpu texture upload")?;
            render.check_device()?;
            if !pending.is_ready() {
                return Ok(None);
            }
        }
        let pending = self.pending.take().unwrap();
        Ok(Some(render.textures.publish_upload(pending)))
    }

    pub(super) fn discard(&mut self, render: &RenderDevice) -> Result<()> {
        self.join_worker()?;
        let Some(pending) = &self.pending else {
            return Ok(());
        };
        if !pending.is_ready() {
            wait_for_texture_work(render).context("discarding wgpu texture upload")?;
        }
        self.pending = None;
        render.check_device()
    }

    pub(super) fn join_worker(&mut self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            self.pending = Some(
                worker
                    .join()
                    .map_err(|_| anyhow::anyhow!("wgpu texture upload worker panicked"))??,
            );
        }
        Ok(())
    }

    pub(super) fn lock_submission(&self) -> MutexGuard<'_, ()> {
        self.submission
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

pub(super) fn wait_for_texture_work(render: &RenderDevice) -> Result<()> {
    render.check_device()?;
    render
        .device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(30)),
        })
        .context("waiting for submitted wgpu texture work")?;
    render.check_device()
}
