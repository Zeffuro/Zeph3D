use std::cell::RefCell;

use anyhow::{Result, bail};
use zeph_rhi::{
    Extent, Frame, LOCAL_SHADOW_ATLAS_COLUMNS, LOCAL_SHADOW_ATLAS_ROWS, LOCAL_SHADOW_TILE_SIZE,
    LocalShadowCache, LocalShadowUpdate, TextureHandle,
};

use super::{
    DEPTH_FORMAT, FrameGeometry, Lighting, MaterialPass, SAMPLED_ATTACHMENT, VERTEX_BUFFERS,
    attachment, depth_attachment, gpu_errors, pipeline, shade_textures, shadow_tile,
};
use crate::{attachments, scoped_gpu_result, timing::Timing};

const ATLAS_EXTENT: Extent = Extent {
    width: LOCAL_SHADOW_ATLAS_COLUMNS * LOCAL_SHADOW_TILE_SIZE,
    height: LOCAL_SHADOW_ATLAS_ROWS * LOCAL_SHADOW_TILE_SIZE,
};
const LIVE_USAGE: wgpu::TextureUsages = SAMPLED_ATTACHMENT.union(wgpu::TextureUsages::COPY_DST);
const STATIC_USAGE: wgpu::TextureUsages =
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::COPY_SRC);

pub(crate) fn supports_local_depth_copy(adapter: &wgpu::Adapter, device: &wgpu::Device) -> bool {
    attachments::supports_format(adapter, device, DEPTH_FORMAT, |features| {
        features.allowed_usages.contains(LIVE_USAGE | STATIC_USAGE)
    })
}

pub(super) struct LocalShadows {
    pub(super) view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    static_depth: Option<wgpu::TextureView>,
    cache: RefCell<LocalShadowCache>,
    update: LocalShadowUpdate,
    shade_groups: [Option<wgpu::BindGroup>; 2],
}

impl LocalShadows {
    pub(super) fn shade_group(&self, cascaded: bool) -> &wgpu::BindGroup {
        self.shade_groups[usize::from(cascaded)]
            .as_ref()
            .expect("local shadow shade bindings were prepared")
    }
}

impl Lighting {
    pub(crate) fn local_shadow_update(&self) -> LocalShadowUpdate {
        self.local_shadows
            .as_ref()
            .map_or(LocalShadowUpdate::Redraw, |local| local.update)
    }

    pub(crate) fn commit_local_shadow_atlas(&self) {
        if let Some(local) = &self.local_shadows {
            local.cache.borrow_mut().commit();
        }
    }

    pub(crate) fn has_pending_local_shadow_atlas(&self) -> bool {
        self.local_shadows
            .as_ref()
            .is_some_and(|local| local.cache.borrow().has_pending_writes())
    }

    pub(crate) fn retire_local_shadow_texture(&mut self, texture: TextureHandle) {
        if let Some(local) = &mut self.local_shadows {
            local.cache.get_mut().retire_texture(texture);
        }
    }

    pub(crate) fn release_static_local_depth(&mut self) {
        if let Some(local) = &mut self.local_shadows
            && local.static_depth.take().is_some()
        {
            local.cache.get_mut().invalidate();
            local.update = LocalShadowUpdate::Redraw;
        }
    }

    pub(super) fn encode_local_shadows(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        frame: Frame<'_>,
        geometry: Option<&FrameGeometry<'_>>,
        timing: Option<(&Timing, u32)>,
    ) {
        let local = self
            .local_shadows
            .as_ref()
            .expect("prepared local shadow atlas");
        let copy = matches!(
            local.update,
            LocalShadowUpdate::Seed | LocalShadowUpdate::Restore
        );
        let copy_timing = timing.filter(|_| copy);
        if let Some((timing, index)) = copy_timing {
            timing.begin_pass_interval(encoder, index);
        }
        let mut depth = depth_attachment(&local.view, wgpu::StoreOp::Store);
        if copy {
            let static_depth = local
                .static_depth
                .as_ref()
                .expect("prepared static local depth");
            if local.update == LocalShadowUpdate::Seed {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Static local shadow depth"),
                    depth_stencil_attachment: Some(depth_attachment(
                        static_depth,
                        wgpu::StoreOp::Store,
                    )),
                    ..Default::default()
                });
                self.draw_local_shadows(&mut pass, frame, geometry, true);
            }
            let destination = local.view.texture();
            encoder.copy_texture_to_texture(
                static_depth.texture().as_image_copy(),
                destination.as_image_copy(),
                destination.size(),
            );
            depth.depth_ops.as_mut().unwrap().load = wgpu::LoadOp::Load;
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Local shadow"),
                depth_stencil_attachment: Some(depth),
                timestamp_writes: timing
                    .filter(|_| !copy)
                    .map(|(timing, index)| timing.pass_writes(index)),
                ..Default::default()
            });
            self.draw_local_shadows(&mut pass, frame, geometry, false);
        }
        if let Some((timing, index)) = copy_timing {
            timing.end_pass_interval(encoder, index);
        }
    }

    fn draw_local_shadows(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: Frame<'_>,
        geometry: Option<&FrameGeometry<'_>>,
        static_seed: bool,
    ) {
        let scene = frame.lighting.unwrap();
        let local = self.local_shadows.as_ref().unwrap();
        let vertices = scene.vertices.len() as u32;
        pass.set_bind_group(0, &self.scene_group, &[]);
        for face in 0..scene.local_shadow_face_count() {
            let x = face % LOCAL_SHADOW_ATLAS_COLUMNS * LOCAL_SHADOW_TILE_SIZE;
            let y = face / LOCAL_SHADOW_ATLAS_COLUMNS * LOCAL_SHADOW_TILE_SIZE;
            shadow_tile(pass, x, y, LOCAL_SHADOW_TILE_SIZE);
            if vertices != 0 {
                pass.set_pipeline(&local.pipeline);
                pass.set_bind_group(0, &self.scene_group, &[]);
                pass.set_vertex_buffer(0, self.vertices.slice(..));
                pass.draw(0..vertices, face..face + 1);
            }
            if let Some(geometry) = geometry {
                self.draw_materials(
                    pass,
                    geometry,
                    frame.draws,
                    MaterialPass::LocalShadow { face, static_seed },
                    None,
                );
            }
        }
    }

    pub(crate) fn prepare_local_shadows(
        &mut self,
        device: &wgpu::Device,
        frame: Frame<'_>,
        depth_copy_supported: &mut bool,
        allow_static_depth: bool,
    ) -> Result<LocalShadowUpdate> {
        if self.local_shadows.is_none()
            && frame
                .lighting
                .is_some_and(|scene| scene.uses_local_shadows())
        {
            self.local_shadows = Some(gpu_errors(
                device,
                "creating wgpu local shadow atlas",
                || {
                    let view = attachment(
                        device,
                        "Local shadow atlas",
                        ATLAS_EXTENT,
                        DEPTH_FORMAT,
                        1,
                        if *depth_copy_supported {
                            LIVE_USAGE
                        } else {
                            SAMPLED_ATTACHMENT
                        },
                    );
                    let pipeline = pipeline(
                        device,
                        &self.geometry,
                        &[Some(&self.scene_layout)],
                        ("vs_local_shadow", &VERTEX_BUFFERS),
                        None,
                        true,
                        1,
                    );
                    LocalShadows {
                        view,
                        pipeline,
                        static_depth: None,
                        cache: RefCell::default(),
                        update: LocalShadowUpdate::Redraw,
                        shade_groups: [None, None],
                    }
                },
            )?);
        }
        let Some(local) = self.local_shadows.as_mut() else {
            return Ok(LocalShadowUpdate::Redraw);
        };
        let cache = local.cache.get_mut();
        local.update = if *depth_copy_supported && allow_static_depth {
            cache.begin_frame_with_static_depth(frame)
        } else if cache.begin_frame(frame) {
            LocalShadowUpdate::Reuse
        } else {
            LocalShadowUpdate::Redraw
        };
        if local.update == LocalShadowUpdate::Seed && local.static_depth.is_none() {
            let allocation = scoped_gpu_result(device, || {
                attachments::attachment_texture(
                    device,
                    "Static local shadow depth",
                    ATLAS_EXTENT,
                    DEPTH_FORMAT,
                    1,
                    STATIC_USAGE,
                )
            })
            .and_then(|texture| {
                scoped_gpu_result(device, || texture.create_view(&Default::default()))
            });
            match allocation {
                Ok(view) => local.static_depth = Some(view),
                Err(wgpu::Error::OutOfMemory { .. }) => {
                    *depth_copy_supported = false;
                    cache.begin_frame(frame);
                    local.update = LocalShadowUpdate::Redraw;
                }
                Err(error) => bail!("creating wgpu static local shadow depth: {error}"),
            }
        }
        if local.update == LocalShadowUpdate::Redraw {
            local.static_depth = None;
        }
        Ok(local.update)
    }

    pub(crate) fn prepare_local_shadow_bindings(
        &mut self,
        device: &wgpu::Device,
        cascaded: bool,
    ) -> Result<()> {
        let local = self.local_shadows.as_mut().expect("local shadow atlas");
        let group = &mut local.shade_groups[usize::from(cascaded)];
        if group.is_none() {
            let directional = if cascaded {
                &self
                    .shadow_atlas
                    .as_ref()
                    .expect("directional shadow atlas")
                    .view
            } else {
                &self.shadow_map
            };
            *group = Some(gpu_errors(
                device,
                "binding wgpu local shadow atlas",
                || {
                    shade_textures(
                        device,
                        &self.shade_layout,
                        [directional, &local.view],
                        &self.environment,
                        &self.environment_sampler,
                        &self.environment_brdf,
                        self.ray_shadows.as_ref().map(|shadows| &shadows.mask),
                    )
                },
            )?);
        }
        Ok(())
    }
}
