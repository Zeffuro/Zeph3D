use anyhow::Result;
use eframe::{egui_wgpu, wgpu};
use zeph_render::{EditorCamera, Project, settings::ResolvedSettings};
use zeph_rhi::{AntiAliasing, Extent};
use zeph_rhi_wgpu::{PreparedWgpuViewport, WgpuViewport};

use super::{Preview, SIZE, ScenePreview, ViewportTarget};

pub(crate) struct ViewportDevice {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl From<&egui_wgpu::RenderState> for ViewportDevice {
    fn from(state: &egui_wgpu::RenderState) -> Self {
        Self {
            adapter: state.adapter.clone(),
            device: state.device.clone(),
            queue: state.queue.clone(),
        }
    }
}

pub(crate) struct PreparedPreview {
    preview: ScenePreview<PreparedWgpuViewport>,
    aa: AntiAliasing,
}

impl PreparedPreview {
    pub(crate) fn prepare(
        state: &ViewportDevice,
        project: &Project,
        index: usize,
        settings: ResolvedSettings,
        aa: AntiAliasing,
        extent: Extent,
    ) -> Result<Self> {
        let viewport = WgpuViewport::new_with_anti_aliasing(
            &state.adapter,
            &state.device,
            &state.queue,
            extent,
            aa,
        )?;
        let mut preview = ScenePreview::new(ViewportTarget::unbound(viewport, aa));
        preview.logical_extent = SIZE;
        preview.select(project, index)?;
        preview.set_graphics_preview(settings);
        let scene = &project.scenes[index];
        let camera = scene
            .cameras
            .play
            .is_some()
            .then(|| EditorCamera::for_scene_with_layers(scene, project.collision_layers()));
        preview.render_with_camera(project, index, camera.as_ref())?;
        Ok(Self {
            preview: preview.map_target(|target| target.viewport.into_prepared()),
            aa,
        })
    }

    pub(crate) fn anti_aliasing(&self) -> AntiAliasing {
        self.aa
    }

    pub(crate) fn bind(self, state: &egui_wgpu::RenderState) -> Preview {
        self.preview.map_target(|viewport| {
            let mut target = ViewportTarget::unbound(viewport.into_viewport(), self.aa);
            target.bind(state);
            target
        })
    }
}
