use std::thread::JoinHandle;

use anyhow::Result;
use zeph_rhi::{Draw, VisibilityFrame};

use crate::texture::Textures;

use super::{
    CpuBatch,
    material::{MaterialPipelines, MaterialProgram, SolidVariants},
};

#[derive(Clone, Copy)]
pub(super) struct AffineRequest {
    target: (wgpu::TextureFormat, u32),
    variants: SolidVariants,
}

impl AffineRequest {
    fn covers(self, requested: Self) -> bool {
        self.target == requested.target && self.variants.contains(requested.variants)
    }

    fn cached(self, direct: Option<&CpuBatch>) -> bool {
        direct
            .and_then(|direct| direct.pipelines.material[1].as_ref())
            .is_some_and(|pipeline| pipeline.matches_affine_target(self.target))
    }
}

struct Job {
    request: AffineRequest,
    handle: JoinHandle<Result<MaterialProgram>>,
    obsolete: bool,
}

#[derive(Default)]
pub(super) struct AffinePreparation {
    enabled: bool,
    pending: Option<Job>,
    #[cfg(test)]
    started: usize,
    #[cfg(test)]
    adopted: usize,
}

impl AffinePreparation {
    pub(super) fn new(backend: wgpu::Backend) -> Self {
        Self {
            enabled: backend == wgpu::Backend::Dx12 && !cfg!(target_arch = "wasm32"),
            pending: None,
            #[cfg(test)]
            started: 0,
            #[cfg(test)]
            adopted: 0,
        }
    }

    pub(super) fn observe(
        &mut self,
        batch: VisibilityFrame<'_>,
        draws: &[Draw],
        target: Option<(wgpu::TextureFormat, u32)>,
    ) -> Option<AffineRequest> {
        let request = target
            .filter(|_| self.enabled && batch.may_use_script_bases())
            .map(|target| AffineRequest {
                target,
                variants: SolidVariants::from_draws(draws, target.1),
            })
            .filter(|request| !request.variants.is_empty());
        self.retain_request(request);
        request
    }

    pub(super) fn retain_request(&mut self, request: Option<AffineRequest>) {
        if let Some(job) = &mut self.pending {
            job.obsolete |= request.is_none_or(|request| !job.request.covers(request));
            if job.obsolete && job.handle.is_finished() {
                let _ = self.pending.take().unwrap().handle.join();
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn start(
        &mut self,
        request: AffineRequest,
        device: &wgpu::Device,
        textures: &mut Textures,
        direct: Option<&CpuBatch>,
    ) -> Result<()> {
        if self.pending.is_some() || request.cached(direct) {
            return Ok(());
        }
        let device = device.clone();
        let texture = textures.layout().clone();
        let detail = textures.detail_layout(&device)?.clone();
        let worker = std::thread::Builder::new()
            .name("zeph-affine-material".into())
            .spawn(move || {
                MaterialProgram::prepare_affine(
                    &device,
                    &texture,
                    &detail,
                    request.target,
                    request.variants,
                )
            });
        if let Ok(handle) = worker {
            self.pending = Some(Job {
                request,
                handle,
                obsolete: false,
            });
            #[cfg(test)]
            {
                self.started += 1;
            }
        } else {
            self.enabled = false;
        }
        Ok(())
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn start(
        &mut self,
        _: AffineRequest,
        _: &wgpu::Device,
        _: &mut Textures,
        _: Option<&CpuBatch>,
    ) -> Result<()> {
        Ok(())
    }

    pub(super) fn adopt(
        &mut self,
        request: AffineRequest,
        device: &wgpu::Device,
        direct: &mut CpuBatch,
    ) -> Result<()> {
        if request.cached(Some(direct)) {
            return Ok(());
        }
        let Some(job) = self
            .pending
            .take_if(|job| !job.obsolete && job.request.covers(request))
        else {
            return Ok(());
        };
        if let Ok(Ok(program)) = job.handle.join() {
            direct.pipelines.material[1] = Some(MaterialPipelines::with_program(
                device,
                &direct.view,
                program,
            )?);
            #[cfg(test)]
            {
                self.adopted += 1;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.started, self.adopted)
    }

    pub(super) fn join(&mut self) {
        if let Some(job) = self.pending.take() {
            let _ = job.handle.join();
        }
    }
}

impl Drop for AffinePreparation {
    fn drop(&mut self) {
        self.join();
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, thread, time::Duration};

    use zeph_rhi::AlphaMode;

    use super::*;

    #[test]
    fn target_change_retires_an_in_flight_affine_program() {
        let draws = [Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: None,
            alpha: AlphaMode::Coverage,
        }];
        let request = |samples| AffineRequest {
            target: (wgpu::TextureFormat::Rgba8UnormSrgb, samples),
            variants: SolidVariants::from_draws(&draws, samples),
        };
        let old = request(1);
        assert!(old.covers(request(1)));
        assert!(!old.covers(request(4)));

        let (release, blocked) = mpsc::channel();
        let handle = thread::spawn(move || {
            blocked.recv_timeout(Duration::from_secs(2))?;
            anyhow::bail!("test worker has no material program")
        });
        let mut preparation = AffinePreparation::new(wgpu::Backend::Dx12);
        preparation.pending = Some(Job {
            request: old,
            handle,
            obsolete: false,
        });
        preparation.retain_request(Some(request(4)));
        let discarded = preparation
            .pending
            .as_ref()
            .is_some_and(|job| job.obsolete && !job.handle.is_finished());
        release.send(()).unwrap();
        preparation.join();
        assert!(discarded);
        assert!(preparation.pending.is_none());
    }
}
