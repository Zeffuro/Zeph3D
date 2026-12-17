use std::{
    thread::{Builder, JoinHandle},
    time::Instant,
};

use anyhow::{Context, Result};
use zeph_asset::Texture;
use zeph_rhi::{OwnedTextureUpload, TextureFormat};

pub(super) struct Preparation(Option<JoinHandle<Result<(OwnedTextureUpload, u128)>>>);

impl Preparation {
    pub(super) fn start(
        texture: Texture,
        first_level: u32,
        format: TextureFormat,
        bytes: u64,
    ) -> Result<Self> {
        let worker = Builder::new()
            .name("texture mip preparation".into())
            .spawn(move || {
                let start = Instant::now();
                let upload = super::super::blocks::prepare(&texture, first_level, format, bytes)?;
                Ok((upload, start.elapsed().as_micros()))
            })
            .context("start texture mip preparation")?;
        Ok(Self(Some(worker)))
    }

    pub(super) fn poll(&mut self) -> Result<Option<(OwnedTextureUpload, u128)>> {
        if !self.0.as_ref().is_some_and(JoinHandle::is_finished) {
            return Ok(None);
        }
        self.0
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("texture mip preparation panicked"))?
            .map(Some)
    }
}

impl Drop for Preparation {
    fn drop(&mut self) {
        if let Some(worker) = self.0.take() {
            let _ = worker.join();
        }
    }
}
