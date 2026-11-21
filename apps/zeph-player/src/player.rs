use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalSize},
    event::{ElementState, MouseButton, WindowEvent},
    event_loop::ActiveEventLoop,
    keyboard::{KeyCode, PhysicalKey},
    window::{Window, WindowId},
};
use zeph_render::{PickTarget, Project, SceneRenderer};
use zeph_rhi::{Extent, FrameStatus, Renderer, TextureHandle};
use zeph_schedule::FIXED_HZ;

use crate::args::{Args, Backend};
use crate::audio::LiveAudio;
use crate::textures::PreparedTexture;
use crate::timings::{Mode, Timings};

pub(super) struct Player {
    args: Args,
    project: Project,
    scene: SceneRenderer,
    output: Option<Output>,
    clock: Animation,
    audio: LiveAudio,
    timings: Option<Timings>,
    presented: u64,
    scene_presented: u32,
    gpu_samples: u64,
    gpu_total_ns: f64,
    error: Option<anyhow::Error>,
}

struct Output {
    renderer: Box<dyn Renderer>,
    window: Arc<Window>,
    occluded: bool,
    cursor: Option<[f64; 2]>,
    textures: Vec<Option<TextureHandle>>,
}

impl Player {
    pub fn new(args: Args, project: Project, scene: usize) -> Result<Self> {
        let scene = args.make_scene(&project, scene)?;
        let clock = Animation::new(args.paused);
        let timings = args.timing_output.as_ref().map(|_| Timings::default());
        let audio = if args.live_audio() {
            LiveAudio::Idle
        } else {
            LiveAudio::Disabled
        };
        Ok(Self {
            args,
            project,
            scene,
            clock,
            audio,
            output: None,
            timings,
            presented: 0,
            scene_presented: 0,
            gpu_samples: 0,
            gpu_total_ns: 0.0,
            error: None,
        })
    }

    pub fn finish(mut self) -> Result<()> {
        self.audio.clear();
        let shutdown = self
            .output
            .take()
            .map(|output| {
                let adapter = output.renderer.adapter_name().to_owned();
                let driver = output.renderer.driver_info().map(str::to_owned);
                let anti_aliasing = output.renderer.anti_aliasing();
                output.renderer.finish()?;
                Ok::<_, anyhow::Error>((adapter, driver, anti_aliasing))
            })
            .transpose();
        if let Some(error) = self.error {
            return Err(error);
        }
        if let Some(target) = self.args.frames {
            let scenes = if self.args.smoke_all {
                self.project.scenes.len()
            } else {
                1
            };
            let expected = u64::from(target.get()) * scenes as u64;
            ensure!(
                self.presented == expected,
                "window closed after {} of {} requested frames",
                self.presented,
                expected
            );
        }
        if let Some((adapter, driver, anti_aliasing)) = shutdown? {
            if let Some((timings, path)) =
                self.timings.as_ref().zip(self.args.timing_output.as_ref())
            {
                timings.write(path, &adapter, driver.as_deref(), Mode::Presented)?;
            }
            println!(
                "{} on {adapter}: {} frame(s) presented (AA {})",
                self.args.backend.name(),
                self.presented,
                anti_aliasing.as_str(),
            );
        }
        if self.gpu_samples != 0 {
            println!(
                "GPU draw mean {:.3} ms across {} frame(s)",
                self.gpu_total_ns / self.gpu_samples as f64 / 1e6,
                self.gpu_samples
            );
        }
        Ok(())
    }

    fn title(&self) -> String {
        format!(
            "{} | {} | {}",
            self.project.title,
            self.project.scenes[self.scene.scene_index()].title,
            self.args.backend.name()
        )
    }

    fn open_window(&self, events: &ActiveEventLoop) -> Result<Output> {
        let window = Arc::new(
            events.create_window(
                Window::default_attributes()
                    .with_title(self.title())
                    .with_inner_size(LogicalSize::new(960, 600)),
            )?,
        );
        let options = self.args.graphics;
        let mut renderer: Box<dyn Renderer> = match self.args.backend {
            Backend::Wgpu => Box::new(zeph_rhi_wgpu::WgpuRenderer::new(window.clone(), options)?),
            Backend::Vulkan => {
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                {
                    Box::new(zeph_rhi_vulkan::VulkanRenderer::new(
                        window.clone(),
                        options,
                    )?)
                }
                #[cfg(not(any(target_os = "windows", target_os = "linux")))]
                anyhow::bail!("native Vulkan is unavailable on this platform. Try --backend wgpu.");
            }
        };
        let anti_aliasing = renderer.anti_aliasing();
        crate::offscreen::report_anti_aliasing(options.anti_aliasing, anti_aliasing);
        let textures = self.upload_textures(renderer.as_mut())?;
        println!(
            "{} on {} | {} | AA {}",
            self.args.backend.name(),
            renderer.adapter_name(),
            self.project.scenes[self.scene.scene_index()].id,
            anti_aliasing.as_str(),
        );
        window.request_redraw();
        Ok(Output {
            renderer,
            window,
            occluded: false,
            cursor: None,
            textures,
        })
    }

    fn redraw(&mut self, events: &ActiveEventLoop) -> Result<()> {
        let output = self.output.as_mut().context("window has no renderer")?;
        if output.occluded || output.window.is_minimized().unwrap_or(false) {
            self.audio.pause();
            output.renderer.resize(Extent::default());
            self.scene.invalidate_pick_frame();
            return Ok(());
        }
        let extent = as_extent(output.window.inner_size());
        output.renderer.resize(extent);
        if !extent.has_area() {
            self.audio.pause();
            return Ok(());
        }
        let time = if self.args.frames.is_some() && self.clock.started.is_some() {
            let nanos =
                (u64::from(self.scene_presented) * 1_000_000_000).div_ceil(u64::from(FIXED_HZ));
            Duration::from_nanos(nanos)
        } else {
            self.clock.elapsed()
        };
        let scene = self.scene.scene_index();
        self.audio.update(
            &self.project.scenes[scene],
            time,
            self.clock.started.is_some(),
        );
        let started = self.timings.as_ref().map(|_| Instant::now());
        let texture = output.textures[scene];
        let frame = self.scene.frame(&self.project, extent, time)?;
        if let FrameStatus::Presented { gpu_ns } =
            frame.submit(output.renderer.as_mut(), texture)?
        {
            if let Some((timings, started)) = self.timings.as_mut().zip(started) {
                timings.record(
                    extent,
                    output.renderer.anti_aliasing(),
                    started.elapsed(),
                    gpu_ns,
                )?;
            }
            zeph_profile::frame_mark(gpu_ns);
            self.presented = self.presented.saturating_add(1);
            self.scene_presented = self.scene_presented.saturating_add(1);
            if let Some(duration) = gpu_ns {
                self.gpu_samples += 1;
                self.gpu_total_ns += duration;
            }
        } else {
            self.scene.invalidate_pick_frame();
        }
        if self
            .args
            .frames
            .is_some_and(|count| self.scene_presented >= count.get())
        {
            if self.args.smoke_all {
                let index = self.scene.scene_index();
                println!(
                    "{}: {} frame(s) presented",
                    self.project.scenes[index].id, self.scene_presented
                );
                if index + 1 < self.project.scenes.len() {
                    return self.switch_scene(index + 1);
                }
            }
            events.exit();
        } else {
            output.window.request_redraw();
        }
        Ok(())
    }

    fn switch_scene(&mut self, index: usize) -> Result<()> {
        let next = self.args.make_scene(&self.project, index);
        #[cfg(all(feature = "gameplay-reload", debug_assertions))]
        if let Err(error) = &next
            && self
                .args
                .gameplay_path(&self.project.scenes[index].id)
                .is_some()
        {
            eprintln!("Scene switch canceled: {error:#}");
            return Ok(());
        }
        self.scene = next?;
        self.scene_presented = 0;
        self.audio
            .select(&self.project, &self.project.scenes[index]);
        self.clock = Animation::new(self.clock.started.is_none());
        let title = self.title();
        if let Some(output) = &self.output {
            output.window.set_title(&title);
            output.window.request_redraw();
        }
        Ok(())
    }

    fn upload_textures(&self, renderer: &mut dyn Renderer) -> Result<Vec<Option<TextureHandle>>> {
        let mut uploaded = HashMap::new();
        for (id, texture) in self.project.texture_assets() {
            let prepared = PreparedTexture::new(texture, self.args.texture_rgba8, |format| {
                renderer.supports_texture_format(format)
            })
            .with_context(|| format!("transcode texture {id}"))?;
            let upload = prepared.upload();
            let (format, levels) = (upload.format, upload.mips.len());
            let handle = renderer
                .upload_texture(upload)
                .with_context(|| format!("upload texture {id}"))?;
            println!("Texture {id} uploaded as {format:?} ({levels} mip levels)");
            uploaded.insert(id, handle);
        }
        self.project
            .scenes
            .iter()
            .map(|scene| {
                scene
                    .texture_id()
                    .map(|id| {
                        uploaded
                            .get(id)
                            .copied()
                            .with_context(|| format!("missing texture {id}"))
                    })
                    .transpose()
            })
            .collect()
    }

    fn handle_key(&mut self, events: &ActiveEventLoop, key: PhysicalKey) {
        if self.args.frames.is_some() && key != PhysicalKey::Code(KeyCode::Escape) {
            return;
        }
        match key {
            PhysicalKey::Code(KeyCode::Escape) => events.exit(),
            PhysicalKey::Code(KeyCode::Tab) => {
                let next = (self.scene.scene_index() + 1) % self.project.scenes.len();
                if let Err(error) = self.switch_scene(next) {
                    self.fail(events, error);
                }
            }
            PhysicalKey::Code(KeyCode::Space) => {
                self.clock.toggle();
                if self.clock.started.is_none() {
                    self.audio.pause();
                }
                if let Some(output) = &self.output {
                    output.window.request_redraw();
                }
            }
            PhysicalKey::Code(KeyCode::KeyD) => self.scene.toggle_collider_debug(),
            PhysicalKey::Code(KeyCode::KeyL) => self.scene.cycle_lighting_view(),
            PhysicalKey::Code(KeyCode::KeyE) => self.scene.cycle_environment(),
            PhysicalKey::Code(KeyCode::BracketLeft) => self.scene.adjust_exposure(-0.5),
            PhysicalKey::Code(KeyCode::BracketRight) => self.scene.adjust_exposure(0.5),
            PhysicalKey::Code(KeyCode::KeyR) => {
                if let Err(error) = self.switch_scene(self.scene.scene_index()) {
                    self.fail(events, error);
                }
            }
            #[cfg(all(feature = "gameplay-reload", debug_assertions))]
            PhysicalKey::Code(KeyCode::F5) => self.reload_gameplay(),
            PhysicalKey::Code(KeyCode::KeyI) => self.scene.toggle_projection(),
            PhysicalKey::Code(KeyCode::ArrowLeft) => self.scene.orbit(-0.15, 0.0),
            PhysicalKey::Code(KeyCode::ArrowRight) => self.scene.orbit(0.15, 0.0),
            PhysicalKey::Code(KeyCode::ArrowUp) => self.scene.orbit(0.0, -0.15),
            PhysicalKey::Code(KeyCode::ArrowDown) => self.scene.orbit(0.0, 0.15),
            PhysicalKey::Code(KeyCode::Equal | KeyCode::NumpadAdd) => self.scene.zoom(-0.35),
            PhysicalKey::Code(KeyCode::Minus | KeyCode::NumpadSubtract) => self.scene.zoom(0.35),
            _ => {}
        }
    }

    #[cfg(all(feature = "gameplay-reload", debug_assertions))]
    fn reload_gameplay(&mut self) {
        let id = &self.project.scenes[self.scene.scene_index()].id;
        let Some(path) = self.args.gameplay_path(id) else {
            return;
        };
        let running = self.clock.started.is_some();
        if running {
            self.clock.toggle();
        }
        // The keyboard event runs between frames, and the dev flag supplies trusted code.
        let result = unsafe { self.scene.reload_gameplay(path) };
        if running {
            self.clock.toggle();
        }
        match result {
            Ok(tick) => println!("Gameplay module {} reloaded at tick {tick}", path.display()),
            Err(error) => eprintln!(
                "Gameplay module {} rejected; active gameplay retained: {error:#}",
                path.display()
            ),
        }
        if let Some(output) = &self.output {
            output.window.request_redraw();
        }
    }

    fn select_at_cursor(&mut self) {
        let Some(output) = self.output.as_ref() else {
            return;
        };
        let Some(cursor) = output.cursor else { return };
        let target = self
            .scene
            .pick(as_extent(output.window.inner_size()), cursor);
        let title = self.title();
        let title = match target {
            Some(PickTarget::Mesh) => format!("{title} | Mesh selected"),
            Some(PickTarget::Sprite(index)) => format!("{title} | Sprite {} selected", index + 1),
            None => title,
        };
        output.window.set_title(&title);
        output.window.request_redraw();
    }

    fn fail(&mut self, events: &ActiveEventLoop, error: anyhow::Error) {
        self.audio.clear();
        self.error = Some(error);
        events.exit();
    }
}

impl ApplicationHandler for Player {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.output.is_none() {
            match self.open_window(events) {
                Ok(output) => {
                    let scene = &self.project.scenes[self.scene.scene_index()];
                    self.audio.select(&self.project, scene);
                    if scene.audio().is_some() {
                        self.clock = Animation::new(self.clock.started.is_none());
                    }
                    self.output = Some(output);
                }
                Err(error) => self.fail(events, error),
            }
        } else if let Some(output) = &self.output {
            output.window.request_redraw();
        }
    }

    fn suspended(&mut self, _events: &ActiveEventLoop) {
        self.audio.pause();
    }

    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(output) = self
            .output
            .as_mut()
            .filter(|output| output.window.id() == id)
        else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::Resized(size) => {
                self.scene.invalidate_pick_frame();
                let extent = as_extent(size);
                if !extent.has_area() || output.window.is_minimized().unwrap_or(false) {
                    self.audio.pause();
                }
                output.renderer.resize(extent);
                output.window.request_redraw();
            }
            WindowEvent::Occluded(hidden) => {
                output.occluded = hidden;
                if hidden {
                    self.audio.pause();
                    self.scene.invalidate_pick_frame();
                    output.renderer.resize(Extent::default());
                } else {
                    output.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                self.handle_key(events, event.physical_key);
            }
            WindowEvent::CursorMoved { position, .. } => {
                output.cursor = Some([position.x, position.y])
            }
            WindowEvent::CursorLeft { .. } => output.cursor = None,
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } if self.args.frames.is_none() => self.select_at_cursor(),
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.redraw(events) {
                    self.fail(events, error);
                }
            }
            _ => {}
        }
    }
}

struct Animation {
    started: Option<Instant>,
    elapsed: Duration,
}

impl Animation {
    fn new(paused: bool) -> Self {
        Self {
            started: (!paused).then(Instant::now),
            elapsed: Duration::ZERO,
        }
    }

    fn elapsed(&self) -> Duration {
        self.elapsed + self.started.map_or(Duration::ZERO, |start| start.elapsed())
    }

    fn toggle(&mut self) {
        if let Some(start) = self.started.take() {
            self.elapsed += start.elapsed();
        } else {
            self.started = Some(Instant::now());
        }
    }
}

fn as_extent(size: PhysicalSize<u32>) -> Extent {
    Extent {
        width: size.width,
        height: size.height,
    }
}
