use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use eframe::{egui, egui_wgpu};
use zeph_render::{Project, SceneCamera, SceneTextureCache};
use zeph_rhi::{AntiAliasing, Extent, ascii::Source};

use super::{PoseSample, Preview, ViewportTarget, tick_time};

const REFRESH_PERIOD: Duration = Duration::from_millis(50);
pub(crate) const CAMERA_MONITOR_EXTENT: Extent = Extent {
    width: 320,
    height: 180,
};

#[derive(Default)]
pub(crate) struct CameraMonitor {
    pub enabled: bool,
    source: Option<(String, String)>,
    surface: Option<Surface>,
    deadline: Option<Instant>,
    pending: bool,
    has_image: bool,
    error: Option<String>,
}

struct Surface {
    target: ViewportTarget,
    textures: SceneTextureCache,
}

impl CameraMonitor {
    pub fn invalidate_cooked_assets(&mut self) {
        self.surface = None;
        self.deadline = None;
        self.pending = self.source.is_some();
        self.has_image = false;
        self.error = None;
    }

    pub fn request(&mut self, source: Option<(&str, &str)>) {
        let current = self
            .source
            .as_ref()
            .map(|(scene, camera)| (scene.as_str(), camera.as_str()));
        if source == current {
            return;
        }
        self.source = source.map(|(scene, camera)| (scene.to_owned(), camera.to_owned()));
        self.has_image = false;
        self.error = None;
        self.pending = self.source.is_some();
        if source.is_none() {
            self.surface = None;
            self.deadline = None;
        }
    }

    pub fn delay(&self, now: Instant) -> Option<Duration> {
        self.pending.then(|| {
            self.deadline.map_or(Duration::ZERO, |deadline| {
                deadline.saturating_duration_since(now)
            })
        })
    }

    pub fn texture(&self) -> Option<egui::TextureId> {
        self.surface
            .as_ref()
            .filter(|_| self.has_image)
            .map(|surface| surface.target.registration().id)
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn needs_render(&mut self, scene: &str, camera: &str, changed: bool) -> bool {
        if self
            .source
            .as_ref()
            .is_none_or(|(wanted_scene, wanted_camera)| {
                scene != wanted_scene || camera != wanted_camera
            })
        {
            return false;
        }
        self.pending |= changed;
        self.delay(Instant::now()) == Some(Duration::ZERO)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The camera monitor borrows the renderer, scene and viewport inputs separately"
    )]
    pub fn render(
        &mut self,
        state: &egui_wgpu::RenderState,
        primary: &mut Preview,
        project: &Project,
        index: usize,
        view: &SceneCamera,
        ascii: Option<Source>,
        camera_override: Option<zeph_render::EditorCamera>,
    ) {
        let now = Instant::now();
        let result = self.draw(state, primary, project, index, view, ascii, camera_override);
        self.pending = false;
        self.deadline = Some(now + REFRESH_PERIOD);
        self.has_image = result.is_ok();
        self.error = result.err().map(|error| format!("{error:#}"));
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Drawing uses the same transient inputs as the camera monitor render call"
    )]
    fn draw(
        &mut self,
        state: &egui_wgpu::RenderState,
        primary: &mut Preview,
        project: &Project,
        index: usize,
        view: &SceneCamera,
        ascii: Option<Source>,
        camera_override: Option<zeph_render::EditorCamera>,
    ) -> Result<()> {
        let elapsed = tick_time(primary.tick());
        let scene = primary
            .scene
            .as_mut()
            .context("Camera preview has no scene")?;
        let camera = camera_override
            .map_or_else(|| scene.sampled_camera(&project.scenes[index], view), Ok)?;
        let surface = match &mut self.surface {
            Some(surface) => surface,
            slot @ None => slot.insert(Surface {
                target: ViewportTarget::new(state, AntiAliasing::Off, CAMERA_MONITOR_EXTENT)?,
                textures: SceneTextureCache::default(),
            }),
        };
        surface.target.viewport.set_ascii_source(ascii)?;
        Preview::render_sample(
            &mut surface.target,
            &mut surface.textures,
            None,
            scene,
            project,
            index,
            PoseSample {
                time: elapsed,
                camera: Some(&camera),
                extent: CAMERA_MONITOR_EXTENT,
                reuse: true,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_monitor_invalidates_old_images_and_defers_until_deadline() {
        let mut monitor = CameraMonitor::default();
        let now = Instant::now();
        monitor.request(Some(("main", "lens")));
        assert_eq!(monitor.delay(now), Some(Duration::ZERO));
        monitor.deadline = Some(now + REFRESH_PERIOD);
        assert_eq!(monitor.delay(now), Some(REFRESH_PERIOD));
        monitor.has_image = true;
        monitor.request(Some(("other", "lens")));
        assert!(!monitor.has_image);
        assert_eq!(monitor.delay(now + REFRESH_PERIOD), Some(Duration::ZERO));
        monitor.request(None);
        assert_eq!(monitor.delay(now), None);
        assert_eq!(monitor.deadline, None);
    }

    #[test]
    #[ignore = "requires a native wgpu adapter"]
    fn camera_monitor_renders_placed_view_then_restores_main_projection() -> Result<()> {
        use crate::viewport_test::benchmark_render_state;
        use zeph_render::EditorCamera;

        let project = Project::read_manifest(
            br#"{
              "version":1,"title":"Preview","default_scene":"main",
              "scenes":[{"id":"main","title":"Main","background":[0.05,0.07,0.09],
                "geometry":{"type":"entities","entities":[
                  {"id":"subject","name":"Subject","visual":{"type":"cube"}},
                  {"id":"anchor","name":"Anchor","transform":{"translation":[0,0,4]}}
                ]},
                "cameras":{"views":[{"id":"lens","name":"Lens","attached_to":"anchor","pose":{
                  "target":[0,0,0],"yaw":0,"pitch":0,"distance":4,"projection":"perspective",
                  "orthographic_depth":24,"fov_y_degrees":60
                }}]}
              }]
            }"#
            .as_slice(),
        )?;
        let scene = &project.scenes[0];
        let camera = scene.cameras.find("lens").unwrap();
        let state = benchmark_render_state()?;
        let main_extent = Extent {
            width: 420,
            height: 260,
        };
        let mut main = Preview::for_egui(&state, AntiAliasing::Off, main_extent)?;
        main.select(&project, 0)?;
        let free = EditorCamera::for_scene(scene);
        main.capture_viewport_projection(true);
        main.render_with_camera(&project, 0, Some(&free))?;
        let before = main.captured_viewport_projection().unwrap();

        let mut monitor = CameraMonitor::default();
        monitor.request(Some(("main", "lens")));
        assert!(monitor.needs_render("main", &camera.id, true));
        main.sample_editor_pose()?;
        monitor.render(&state, &mut main, &project, 0, camera, None, None);
        assert!(monitor.error().is_none(), "{:?}", monitor.error());
        assert_ne!(
            monitor.texture().context("monitor texture")?,
            main.texture_id()
        );
        let alternate = main.captured_viewport_projection().unwrap();
        assert_eq!(alternate.extent(), CAMERA_MONITOR_EXTENT);
        assert_ne!(alternate.clip_from_world(), before.clip_from_world());

        main.render_editor_pose(&project, 0, Some(&free), true)?;
        assert_eq!(main.captured_viewport_projection(), Some(before));
        assert_eq!(main.tick(), 0);
        monitor.request(None);
        assert!(monitor.surface.is_none());
        Ok(())
    }
}
