use anyhow::Result;
use glam::Mat4;
use zeph_rhi::MaterialDecalFrame;

use super::{LINEAR_FORMAT, bind, fullscreen, pipeline, target, texture, uniform};
use crate::{attachments::HDR_FORMAT, gpu_errors};

mod decal_history;
use decal_history::DecalHistory;
#[cfg(windows)]
mod decal_response;
#[cfg(windows)]
use decal_response::DecalResponse;

pub(super) struct Inputs<'a> {
    pub source: &'a wgpu::TextureView,
    pub motion: &'a wgpu::TextureView,
    pub depth: [&'a wgpu::TextureView; 2],
    pub color: [&'a wgpu::TextureView; 2],
    pub settings: &'a wgpu::Buffer,
    pub material_decals: bool,
    #[cfg(windows)]
    pub decal_response: bool,
}

pub(super) struct HdrResolve {
    reprojection: wgpu::RenderPipeline,
    present: wgpu::RenderPipeline,
    transform: wgpu::Buffer,
    decal_history: Option<DecalHistory>,
    #[cfg(windows)]
    decal_response: Option<DecalResponse>,
    prepared: Option<Prepared>,
}

struct Prepared {
    source: wgpu::TextureView,
    motion: wgpu::TextureView,
    depth: [wgpu::TextureView; 2],
    color: [wgpu::TextureView; 2],
    settings: wgpu::Buffer,
    resolve: wgpu::RenderPipeline,
    groups: [Groups; 2],
}

struct Groups {
    reprojection: wgpu::BindGroup,
    resolve: wgpu::BindGroup,
    decal_resolve: Option<wgpu::BindGroup>,
    present: wgpu::BindGroup,
}

impl HdrResolve {
    pub(super) fn new(device: &wgpu::Device) -> Result<Self> {
        gpu_errors(device, "creating HDR temporal pipelines", || {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("HDR temporal shader"),
                source: wgpu::ShaderSource::Wgsl(
                    concat!(
                        include_str!("../../../shaders/viewport/reprojection.wgsl"),
                        include_str!("../../../shaders/viewport/temporal/settings.wgsl"),
                        include_str!("../../../shaders/viewport/temporal/resolve.wgsl"),
                        include_str!("../../../shaders/viewport/temporal/hdr/reproject.wgsl"),
                    )
                    .into(),
                ),
            });
            let reprojection = pipeline(
                device,
                &shader,
                ("HDR temporal reprojection", None),
                ("vs_fullscreen", "fs_reproject"),
                &[],
                &[target(LINEAR_FORMAT)],
                None,
            );
            let present = pipeline(
                device,
                &shader,
                ("HDR temporal composition input", None),
                ("vs_fullscreen", "fs_present"),
                &[],
                &[target(HDR_FORMAT)],
                None,
            );
            let transform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("HDR temporal camera transform"),
                size: size_of::<[[f32; 4]; 4]>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            Self {
                reprojection,
                present,
                transform,
                decal_history: None,
                #[cfg(windows)]
                decal_response: None,
                prepared: None,
            }
        })
    }

    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        resolve: &wgpu::RenderPipeline,
        input: Inputs<'_>,
    ) -> Result<()> {
        #[cfg(windows)]
        let response_ready = self.decal_response.is_some() == input.decal_response;
        #[cfg(not(windows))]
        let response_ready = true;
        if response_ready
            && self.prepared.as_ref().is_some_and(|prepared| {
                &prepared.source == input.source
                    && &prepared.motion == input.motion
                    && prepared.depth.each_ref() == input.depth
                    && prepared.color.each_ref() == input.color
                    && &prepared.settings == input.settings
                    && &prepared.resolve == resolve
                    && (!input.material_decals || prepared.groups[0].decal_resolve.is_some())
            })
        {
            return Ok(());
        }

        if input.material_decals && self.decal_history.is_none() {
            self.decal_history = Some(DecalHistory::new(device)?);
        }
        #[cfg(windows)]
        {
            self.decal_response = if input.decal_response {
                Some(DecalResponse::new(
                    device,
                    &input,
                    self.decal_history
                        .as_ref()
                        .expect("prepared material decal history"),
                )?)
            } else {
                None
            };
        }
        self.prepared = Some(gpu_errors(device, "binding HDR temporal inputs", || {
            let groups = std::array::from_fn(|write| {
                let previous = write ^ 1;
                Groups {
                    reprojection: bind(
                        device,
                        &self.reprojection,
                        "HDR temporal depth input",
                        &[
                            texture(0, input.depth[write]),
                            texture(1, input.depth[previous]),
                            uniform(2, &self.transform),
                            uniform(3, input.settings),
                        ],
                    ),
                    resolve: bind(
                        device,
                        resolve,
                        "HDR temporal resolve input",
                        &[
                            texture(0, input.source),
                            texture(1, input.motion),
                            texture(2, input.color[previous]),
                            uniform(3, input.settings),
                        ],
                    ),
                    decal_resolve: self
                        .decal_history
                        .as_ref()
                        .filter(|_| input.material_decals)
                        .map(|decals| decals.bind(device, &input, write)),
                    present: bind(
                        device,
                        &self.present,
                        "HDR temporal resolved color",
                        &[texture(4, input.color[write])],
                    ),
                }
            });
            Prepared {
                source: input.source.clone(),
                motion: input.motion.clone(),
                depth: input.depth.map(Clone::clone),
                color: input.color.map(Clone::clone),
                settings: input.settings.clone(),
                resolve: resolve.clone(),
                groups,
            }
        })?);
        Ok(())
    }

    pub(super) fn write(
        &self,
        queue: &wgpu::Queue,
        previous_clip_from_current_clip: [[f32; 4]; 4],
    ) {
        queue.write_buffer(
            &self.transform,
            0,
            bytemuck::bytes_of(&previous_clip_from_current_clip),
        );
    }

    pub(super) fn write_decal_history(
        &self,
        queue: &wgpu::Queue,
        cameras: [Mat4; 2],
        frame: MaterialDecalFrame<'_>,
        use_tiles: bool,
        zero: bool,
    ) {
        self.decal_history
            .as_ref()
            .expect("prepared material decal temporal resolve")
            .write(queue, cameras, frame, use_tiles, zero);
    }

    #[cfg(windows)]
    pub(super) fn decal_response(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        write: usize,
    ) -> Option<&wgpu::Texture> {
        self.decal_response
            .as_ref()
            .map(|response| response.encode(encoder, write))
    }

    pub(super) fn resolve(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        resolve: &wgpu::RenderPipeline,
        write: usize,
        material_decals: bool,
    ) {
        let prepared = self.prepared.as_ref().unwrap();
        let groups = &prepared.groups[write];
        let (pipeline, group) = if material_decals {
            let decals = self
                .decal_history
                .as_ref()
                .expect("prepared material decal temporal resolve");
            (&decals.pipeline, groups.decal_resolve.as_ref().unwrap())
        } else {
            (resolve, &groups.resolve)
        };
        fullscreen(
            encoder,
            "HDR temporal resolve",
            (pipeline, group),
            &prepared.color[write],
            None,
        );
    }

    pub(super) fn reproject_depth(&self, encoder: &mut wgpu::CommandEncoder, write: usize) {
        let prepared = self.prepared.as_ref().unwrap();
        fullscreen(
            encoder,
            "HDR temporal reprojection",
            (&self.reprojection, &prepared.groups[write].reprojection),
            &prepared.motion,
            None,
        );
    }

    #[cfg(windows)]
    pub(super) fn present_input(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        destination: &wgpu::TextureView,
    ) {
        let group = bind(
            device,
            &self.present,
            "HDR temporal opaque color",
            &[texture(4, source)],
        );
        fullscreen(
            encoder,
            "HDR temporal opaque color",
            (&self.present, &group),
            destination,
            None,
        );
    }

    pub(super) fn present(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        destination: &wgpu::TextureView,
        write: usize,
    ) {
        fullscreen(
            encoder,
            "HDR temporal composition input",
            (
                &self.present,
                &self.prepared.as_ref().unwrap().groups[write].present,
            ),
            destination,
            None,
        );
    }
}
