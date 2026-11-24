use std::cell::RefCell;

use anyhow::Result;
use zeph_rhi::{
    Draw, Extent, Frame, LOCAL_SHADOW_ATLAS_COLUMNS, LOCAL_SHADOW_ATLAS_ROWS,
    LOCAL_SHADOW_TILE_SIZE, LocalShadowCache,
};

use super::{
    DEPTH_FORMAT, FrameGeometry, Lighting, MaterialPass, SAMPLED_ATTACHMENT, VERTEX_BUFFERS,
    attachment, gpu_errors, pipeline, shade_textures, shadow_tile,
};

pub(super) struct LocalShadows {
    pub(super) view: wgpu::TextureView,
    pub(super) pipeline: wgpu::RenderPipeline,
    cache: RefCell<LocalShadowCache>,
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
    pub(crate) fn reuse_local_shadow_atlas(&self, frame: Frame<'_>) -> bool {
        self.local_shadows
            .as_ref()
            .is_some_and(|local| local.cache.borrow_mut().begin_frame(frame))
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

    pub(in crate::lighting) fn draw_local_shadows(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: &wgpu::RenderPipeline,
        vertices: u32,
        draws: &[Draw],
        geometry: Option<&FrameGeometry<'_>>,
        face_count: u32,
    ) {
        for face in 0..face_count {
            let x = face % LOCAL_SHADOW_ATLAS_COLUMNS * LOCAL_SHADOW_TILE_SIZE;
            let y = face / LOCAL_SHADOW_ATLAS_COLUMNS * LOCAL_SHADOW_TILE_SIZE;
            shadow_tile(pass, x, y, LOCAL_SHADOW_TILE_SIZE);
            if vertices != 0 {
                pass.set_pipeline(pipeline);
                pass.set_vertex_buffer(0, self.vertices.slice(..));
                pass.draw(0..vertices, face..face + 1);
            }
            if let Some(geometry) = geometry {
                self.draw_materials(pass, geometry, draws, MaterialPass::LocalShadow { face });
            }
        }
    }

    pub(crate) fn prepare_local_shadows(
        &mut self,
        device: &wgpu::Device,
        cascaded: bool,
    ) -> Result<()> {
        if self.local_shadows.is_none() {
            self.local_shadows = Some(gpu_errors(
                device,
                "creating wgpu local shadow atlas",
                || {
                    let view = attachment(
                        device,
                        "Local shadow atlas",
                        Extent {
                            width: LOCAL_SHADOW_ATLAS_COLUMNS * LOCAL_SHADOW_TILE_SIZE,
                            height: LOCAL_SHADOW_ATLAS_ROWS * LOCAL_SHADOW_TILE_SIZE,
                        },
                        DEPTH_FORMAT,
                        1,
                        SAMPLED_ATTACHMENT,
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
                        cache: RefCell::default(),
                        shade_groups: [None, None],
                    }
                },
            )?);
        }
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
