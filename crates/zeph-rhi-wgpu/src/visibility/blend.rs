use anyhow::Result;
use wgpu::BufferUsages as Usage;
use zeph_rhi::{
    BufferUpdate, Draw, Frame, IndexedBlend, IndexedBlendRun, IndexedTransparency, VisibilityView,
};

use super::{
    VisibilityRaster,
    basis_stream::BasisStream,
    buffer,
    material::{MaterialPass, MaterialPipelines},
};
use crate::{gpu_errors, texture::Textures};

#[derive(Default)]
pub(super) struct BlendInstances {
    batch: IndexedBlend,
    uploaded: Option<(u64, wgpu::Buffer)>,
    basis: BasisStream,
    raster: Option<BlendRaster>,
}

struct BlendRaster {
    view: wgpu::Buffer,
    pipelines: [[Option<MaterialPipelines>; 2]; 2],
}

fn pipeline_index(mode: IndexedTransparency) -> usize {
    usize::from(mode == IndexedTransparency::Weighted)
}

pub(crate) struct BlendDraws<'a> {
    pub instances: &'a wgpu::Buffer,
    pub basis: Option<&'a wgpu::Buffer>,
    pub runs: &'a [IndexedBlendRun],
}

pub(crate) struct IndexedBlendWork {
    pub runs: usize,
    pub instances: usize,
    pub indices: usize,
    pub transparency: Option<IndexedTransparency>,
    pub weighted_attachment_bytes: u64,
}

impl BlendInstances {
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: Frame<'_>,
        raster: VisibilityRaster,
        textures: &mut Textures,
    ) -> Result<BufferUpdate> {
        let VisibilityRaster {
            target,
            mode,
            temporal,
            ..
        } = raster;
        let Some(mode) = mode else {
            return Ok(BufferUpdate::None);
        };
        self.batch.prepare_for(frame, mode)?;
        if self.batch.runs().is_empty() {
            return Ok(BufferUpdate::None);
        }
        let revision = self.batch.revision();
        let update = if self
            .uploaded
            .as_ref()
            .is_none_or(|(current, _)| *current != revision)
        {
            self.basis
                .write(device, queue, self.batch.basis_vertices())?;
            let bytes = bytemuck::cast_slice(self.batch.instances());
            let size = bytes.len() as u64;
            let replacement = gpu_errors(device, "uploading indexed blend instances", || {
                if let Some((_, current)) = self.uploaded.as_ref().filter(|(_, b)| b.size() >= size)
                {
                    queue.write_buffer(current, 0, bytes);
                    return None;
                }
                let new = buffer(
                    device,
                    "Indexed blend instances",
                    size.next_power_of_two(),
                    Usage::VERTEX | Usage::COPY_DST,
                );
                queue.write_buffer(&new, 0, bytes);
                Some(new)
            })?;
            if let Some(buffer) = replacement {
                self.uploaded = Some((revision, buffer));
            } else {
                self.uploaded.as_mut().unwrap().0 = revision;
            }
            BufferUpdate::Upload
        } else {
            BufferUpdate::Resident
        };
        if frame.lighting.is_none() {
            if self.raster.is_none() {
                self.raster = Some(gpu_errors(device, "creating indexed blend view", || {
                    BlendRaster {
                        view: buffer(
                            device,
                            "Indexed blend view",
                            size_of::<VisibilityView>() as u64,
                            Usage::UNIFORM | Usage::COPY_DST,
                        ),
                        pipelines: Default::default(),
                    }
                })?);
            }
            let raster = self.raster.as_mut().unwrap();
            let basis = self.basis.get().is_some();
            MaterialPipelines::prepare(
                &mut raster.pipelines[pipeline_index(mode)][usize::from(basis)],
                device,
                textures,
                (&raster.view, None),
                target,
                MaterialPass::Blend(mode),
                basis,
            )?;
            if !temporal {
                self.write_view(queue, frame.visibility.unwrap().view);
            }
        }
        Ok(update)
    }

    pub(super) fn write_view(&self, queue: &wgpu::Queue, view: VisibilityView) {
        queue.write_buffer(
            &self.raster.as_ref().unwrap().view,
            0,
            bytemuck::bytes_of(&view),
        );
    }

    pub(super) fn draws(&self) -> Option<BlendDraws<'_>> {
        let runs = self.batch.runs();
        (!runs.is_empty()).then(|| BlendDraws {
            instances: &self.uploaded.as_ref().unwrap().1,
            basis: self.basis.get(),
            runs,
        })
    }

    pub(super) fn work(&self, draws: &[Draw]) -> IndexedBlendWork {
        let runs = self.batch.runs();
        IndexedBlendWork {
            runs: runs.len(),
            instances: runs.iter().map(|run| run.instance_count as usize).sum(),
            indices: runs
                .iter()
                .map(|run| {
                    draws[run.draw_index].vertex_count as usize * run.instance_count as usize
                })
                .sum(),
            transparency: None,
            weighted_attachment_bytes: 0,
        }
    }

    pub(super) fn visible_ids(&self) -> Option<&[u32]> {
        self.batch.visible_ids()
    }

    pub(super) fn draw_raster(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        textures: &Textures,
        draws: &[Draw],
        mode: IndexedTransparency,
    ) {
        let Some(blend) = self.draws() else { return };
        let basis = self.basis.get();
        let material = self.raster.as_ref().unwrap().pipelines[pipeline_index(mode)]
            [usize::from(basis.is_some())]
        .as_ref()
        .unwrap();
        pass.set_vertex_buffer(1, blend.instances.slice(..));
        if let Some(basis) = basis {
            pass.set_vertex_buffer(2, basis.slice(..));
        }
        pass.set_bind_group(3, &material.view, &[]);
        let mut active = None;
        for run in blend.runs {
            let draw = draws[run.draw_index];
            if active != draw.texture {
                material.bind_material(pass, textures, draw);
                active = draw.texture;
            }
            draw_run(pass, draw, run);
        }
    }
}

pub(crate) fn draw_run(pass: &mut wgpu::RenderPass<'_>, draw: Draw, run: &IndexedBlendRun) {
    pass.draw_indexed(
        draw.first_vertex..draw.first_vertex + draw.vertex_count,
        0,
        run.first_instance..run.first_instance + run.instance_count,
    );
}
