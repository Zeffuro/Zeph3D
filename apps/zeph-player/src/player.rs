use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use winit::{
    dpi::{LogicalSize, PhysicalSize, Size},
    event_loop::ActiveEventLoop,
    keyboard::{KeyCode, PhysicalKey},
    window::Window,
};
use zeph_render::{
    PickTarget, Project, SceneRenderer, SceneTextureCache,
    action_replay::RuntimeInput as RecordedInput,
};
use zeph_rhi::{AntiAliasing, Extent, FrameStatus, Renderer};

use crate::args::{Args, Backend};
use crate::audio::LiveAudio;
use crate::capture::fixed_time;
use crate::input::LiveInput;
use crate::temporal::{History, Sample};
use crate::timings::{Mode, Timings};

mod events;
mod recording;
mod stats;
mod ui;

use recording::LiveRecording;

pub(super) struct Player {
    args: Args,
    project: Project,
    scene: SceneRenderer,
    output: Option<Output>,
    clock: Animation,
    input: LiveInput,
    recording: Option<LiveRecording>,
    suspended: bool,
    audio: LiveAudio,
    temporal: Option<History>,
    timings: Option<Timings>,
    stats: stats::Stats,
    presented: u64,
    scene_presented: u32,
    gpu_samples: u64,
    gpu_total_ns: f64,
    error: Option<anyhow::Error>,
}

struct Output {
    ime: ui::ImeState,
    clipboard: ui::Clipboard,
    renderer: Box<dyn Renderer>,
    window: Arc<Window>,
    occluded: bool,
    focused: bool,
    cursor: Option<[f64; 2]>,
    character_orbit: bool,
    shift_pressed: bool,
    control_pressed: bool,
    textures: SceneTextureCache,
}

impl Player {
    pub fn new(args: Args, project: Project, index: usize) -> Result<Self> {
        let mut scene = args.make_scene(&project, index)?;
        ui::configure_default(&args, &mut scene);
        let clock = Animation::new(args.paused);
        let input = LiveInput::new(project.input_map(), scene.has_duel())?;
        let recording = args
            .record_action_replay
            .as_deref()
            .map(|path| LiveRecording::new(&project, &mut scene, index, path))
            .transpose()?;
        let timings = args.timing_output.as_ref().map(|_| Timings::default());
        let temporal = History::new(args.graphics.anti_aliasing);
        let stats = stats::Stats::new(args.stats);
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
            input,
            recording,
            suspended: false,
            audio,
            temporal,
            output: None,
            timings,
            stats,
            presented: 0,
            scene_presented: 0,
            gpu_samples: 0,
            gpu_total_ns: 0.0,
            error: None,
        })
    }

    pub fn finish(mut self) -> Result<()> {
        self.collect_recorded_menu();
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
                let mode = if self.args.ascii.is_some() {
                    Mode::PresentedAscii
                } else {
                    Mode::Presented
                };
                timings.write(path, &adapter, driver.as_deref(), mode)?;
            }
            println!(
                "{} on {adapter}: {} frame(s) presented (AA {})",
                self.args.backend.name(),
                self.presented,
                anti_aliasing.as_str(),
            );
            if let Some(samples) = self.temporal.as_ref().and_then(History::samples) {
                println!("Temporal AA history: {samples} sample(s)");
            }
        }
        if self.gpu_samples != 0 {
            println!(
                "GPU draw mean {:.3} ms across {} frame(s)",
                self.gpu_total_ns / self.gpu_samples as f64 / 1e6,
                self.gpu_samples
            );
        }
        if let Some((recording, path)) = self
            .recording
            .zip(self.args.record_action_replay.as_deref())
        {
            recording.finish(path)?;
        }
        Ok(())
    }

    fn title(&self) -> String {
        format!(
            "{} | {} | {}{}",
            self.project.title,
            self.project.scenes[self.scene.scene_index()].title,
            self.args.backend.name(),
            if self.recording.is_some() {
                " | Recording"
            } else {
                ""
            }
        )
    }

    fn open_window(&self, events: &ActiveEventLoop) -> Result<Output> {
        let size = self.args.render_size.map_or_else(
            || Size::Logical(LogicalSize::new(960.0, 600.0)),
            |extent| Size::Physical(PhysicalSize::new(extent.width, extent.height)),
        );
        let window = Arc::new(
            events.create_window(
                Window::default_attributes()
                    .with_title(self.title())
                    .with_inner_size(size),
            )?,
        );
        let options = self.args.graphics;
        let mut renderer: Box<dyn Renderer> = match (self.args.backend, self.args.ascii) {
            (Backend::Wgpu, Some(source)) => {
                Box::new(zeph_rhi_wgpu::WgpuRenderer::new_with_ascii_source(
                    window.clone(),
                    options,
                    source,
                )?)
            }
            (Backend::Wgpu, None) => {
                Box::new(zeph_rhi_wgpu::WgpuRenderer::new(window.clone(), options)?)
            }
            (Backend::Vulkan, _) => {
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                {
                    use zeph_rhi_vulkan::VulkanRenderer;
                    Box::new(match self.args.ascii {
                        Some(source) => {
                            VulkanRenderer::new_with_ascii_source(window.clone(), options, source)?
                        }
                        None => VulkanRenderer::new(window.clone(), options)?,
                    })
                }
                #[cfg(not(any(target_os = "windows", target_os = "linux")))]
                anyhow::bail!("native Vulkan is unavailable on this platform. Try --backend wgpu.");
            }
        };
        let effective = renderer.anti_aliasing();
        let aa = if options.anti_aliasing == AntiAliasing::Taa {
            "taa requested"
        } else {
            crate::offscreen::report_anti_aliasing(options.anti_aliasing, effective);
            effective.as_str()
        };
        let textures = self.upload_textures(renderer.as_mut())?;
        println!(
            "{} on {} | {} | AA {aa}",
            self.args.backend.name(),
            renderer.adapter_name(),
            self.project.scenes[self.scene.scene_index()].id,
        );
        let focused = window.has_focus();
        window.request_redraw();
        Ok(Output {
            ime: ui::ImeState::default(),
            clipboard: ui::Clipboard::default(),
            renderer,
            window,
            occluded: false,
            focused,
            cursor: None,
            character_orbit: false,
            shift_pressed: false,
            control_pressed: false,
            textures,
        })
    }

    fn redraw(&mut self, events: &ActiveEventLoop) -> Result<()> {
        if self.suspended {
            return Ok(());
        }
        let output = self.output.as_mut().context("window has no renderer")?;
        if output.occluded || output.window.is_minimized().unwrap_or(false) {
            if let Some(history) = &mut self.temporal {
                history.invalidate();
            }
            self.audio.pause();
            self.input.set_active(false, self.clock.elapsed());
            output.renderer.resize(Extent::default());
            self.scene.invalidate_pick_frame();
            ui::clear_pointers(&mut self.scene);
            return Ok(());
        }
        let extent = as_extent(output.window.inner_size());
        output.renderer.resize(extent);
        if !extent.has_area() {
            if let Some(history) = &mut self.temporal {
                history.invalidate();
            }
            self.audio.pause();
            self.input.set_active(false, self.clock.elapsed());
            ui::clear_pointers(&mut self.scene);
            return Ok(());
        }
        self.stats.sync(
            output.renderer.as_mut(),
            extent,
            output.window.scale_factor(),
            self.temporal.as_ref().and_then(History::samples),
            self.args.graphics.gpu_timing,
            self.args.backend,
        )?;
        let has_input = self.project.scenes[self.scene.scene_index()].uses_action_input();
        if let Some(menu) = self.scene.menu_mut() {
            menu.set_pixel_scale(output.window.scale_factor() as f32);
            if self.recording.is_some() {
                menu.layout([extent.width as f32, extent.height as f32], [0.0; 4])?;
            }
        }
        let consumed = has_input
            && match self.input.route_menu(&mut self.scene) {
                Ok(consumed) => consumed,
                Err(error) => {
                    ui::report_error(&output.window, error);
                    true
                }
            };
        let menu_paused = self.scene.menu().is_some_and(|menu| menu.is_paused());
        self.clock.set_menu_paused(menu_paused);
        let mut time = if self.args.frames.is_some() && self.clock.started.is_some() {
            fixed_time(u64::from(self.scene_presented))
        } else {
            self.clock.elapsed()
        };
        let scene = self.scene.scene_index();
        let fixed_pose = self.recording.is_some();
        if let Some(recording) = &mut self.recording {
            recording.collect_menu(&mut self.scene, extent, output.window.scale_factor() as f32);
            let menu_captures = self
                .scene
                .menu()
                .is_some_and(zeph_ui::menu::Menu::captures_gameplay);
            time = recording.advance(
                &mut self.input,
                &mut self.scene,
                time,
                self.clock.started.is_none() || (consumed && !menu_captures),
            )?;
        }
        self.audio.update(
            &self.project.scenes[scene],
            time,
            self.clock.started.is_some(),
        );
        let started = (self.timings.is_some() || self.stats.enabled).then(Instant::now);
        let mut prep = Duration::ZERO;
        if has_input && !fixed_pose {
            self.input
                .advance(&mut self.scene, time, consumed || menu_paused)?;
        }
        let status = if let Some(history) = &mut self.temporal {
            history.draw(
                &mut self.scene,
                &self.project,
                &output.textures,
                Sample {
                    extent,
                    time,
                    fixed_pose,
                    camera: None,
                },
                |frame, input, continuous| {
                    if self.stats.enabled {
                        prep = started.unwrap().elapsed();
                    }
                    output.renderer.draw_with_temporal(frame, input, continuous)
                },
            )?
        } else {
            let sprite = self.project.scenes[scene].texture_id();
            let frame = if fixed_pose {
                self.scene
                    .frame_at_current_pose(&self.project, extent, time)?
            } else {
                self.scene.frame(&self.project, extent, time)?
            };
            frame.with_textures(&output.textures, sprite, |frame| {
                if self.stats.enabled {
                    prep = started.unwrap().elapsed();
                }
                output.renderer.draw(frame)
            })?
        };
        output.ime.sync(
            &output.window,
            self.scene.menu(),
            has_input && !self.project.scenes[scene].uses_shaped_ui_font(),
        );
        if let FrameStatus::Presented { gpu_ns } = status {
            if self.stats.enabled {
                self.stats.record(Instant::now(), prep, gpu_ns);
            }
            if self.temporal.is_some() && self.scene_presented == 0 {
                crate::offscreen::report_anti_aliasing(
                    self.args.graphics.anti_aliasing,
                    output.renderer.anti_aliasing(),
                );
            }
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
        let next = next?;
        let input = LiveInput::new(self.project.input_map(), next.has_duel())?;
        self.scene = next;
        self.invalidate_temporal();
        self.input = input;
        ui::configure_default(&self.args, &mut self.scene);
        self.scene_presented = 0;
        self.stats.reset();
        self.audio
            .select(&self.project, &self.project.scenes[index]);
        self.clock = Animation::new(self.clock.manually_paused);
        self.refresh_input();
        let title = self.title();
        if let Some(output) = &self.output {
            output.window.set_title(&title);
            output.window.request_redraw();
        }
        Ok(())
    }

    fn uses_action_input(&self) -> bool {
        self.project.scenes[self.scene.scene_index()].uses_action_input()
    }

    fn collect_recorded_menu(&mut self) {
        if let Some((recording, output)) = self.recording.as_mut().zip(self.output.as_ref()) {
            recording.collect_menu(
                &mut self.scene,
                as_extent(output.window.inner_size()),
                output.window.scale_factor() as f32,
            );
        }
    }

    fn record_event(&mut self, input: RecordedInput) {
        if let Some(recording) = &mut self.recording {
            recording.event(input);
        }
    }

    fn invalidate_temporal(&mut self) {
        if let Some(history) = &mut self.temporal {
            history.invalidate();
        }
    }

    fn refresh_input(&mut self) {
        let active = self.uses_action_input()
            && self.args.frames.is_none()
            && !self.suspended
            && (self.clock.started.is_some() || self.scene.menu().is_some())
            && self.output.as_ref().is_some_and(|output| {
                output.focused
                    && !output.occluded
                    && !output.window.is_minimized().unwrap_or(false)
                    && as_extent(output.window.inner_size()).has_area()
            });
        self.input.set_active(active, self.clock.elapsed());
        if !active {
            ui::clear_pointers(&mut self.scene);
        }
    }

    fn upload_textures(&self, renderer: &mut dyn Renderer) -> Result<SceneTextureCache> {
        let mut cache = SceneTextureCache::default();
        cache.prepare_project_batched(&self.project, |sources| {
            crate::textures::upload_window(renderer, sources, self.args.texture_rgba8)
        })?;
        Ok(cache)
    }

    fn handle_key(&mut self, events: &ActiveEventLoop, key: PhysicalKey) {
        if self.args.frames.is_some() && key != PhysicalKey::Code(KeyCode::Escape) {
            return;
        }
        match key {
            PhysicalKey::Code(KeyCode::Escape) => events.exit(),
            PhysicalKey::Code(KeyCode::Tab) if self.recording.is_none() => {
                let next = (self.scene.scene_index() + 1) % self.project.scenes.len();
                if let Err(error) = self.switch_scene(next) {
                    self.fail(events, error);
                }
            }
            PhysicalKey::Code(KeyCode::Space) => {
                self.clock.toggle();
                self.refresh_input();
                if self.clock.started.is_none() {
                    self.audio.pause();
                }
                if let Some(output) = &self.output {
                    output.window.request_redraw();
                }
            }
            PhysicalKey::Code(KeyCode::KeyD) => {
                self.scene.toggle_collider_debug();
                self.invalidate_temporal();
            }
            PhysicalKey::Code(KeyCode::KeyL) => {
                self.scene.cycle_lighting_view();
                self.invalidate_temporal();
            }
            PhysicalKey::Code(KeyCode::KeyE) => {
                self.scene.cycle_environment();
                self.invalidate_temporal();
            }
            PhysicalKey::Code(KeyCode::BracketLeft) => self.scene.adjust_exposure(-0.5),
            PhysicalKey::Code(KeyCode::BracketRight) => self.scene.adjust_exposure(0.5),
            PhysicalKey::Code(KeyCode::KeyR) if self.recording.is_none() => {
                if let Err(error) = self.switch_scene(self.scene.scene_index()) {
                    self.fail(events, error);
                }
            }
            #[cfg(all(feature = "gameplay-reload", debug_assertions))]
            PhysicalKey::Code(KeyCode::F5) => self.reload_gameplay(),
            PhysicalKey::Code(KeyCode::KeyI) => {
                self.scene.toggle_projection();
                self.record_event(RecordedInput::ToggleProjection);
                self.invalidate_temporal();
            }
            PhysicalKey::Code(KeyCode::ArrowLeft) => self.scene.orbit(-0.15, 0.0),
            PhysicalKey::Code(KeyCode::ArrowRight) => self.scene.orbit(0.15, 0.0),
            PhysicalKey::Code(KeyCode::ArrowUp) => self.scene.orbit(0.0, -0.15),
            PhysicalKey::Code(KeyCode::ArrowDown) => self.scene.orbit(0.0, 0.15),
            PhysicalKey::Code(KeyCode::Equal | KeyCode::NumpadAdd) => {
                self.scene.zoom(-0.35);
                self.record_event(RecordedInput::Zoom {
                    distance_delta: -0.35,
                });
            }
            PhysicalKey::Code(KeyCode::Minus | KeyCode::NumpadSubtract) => {
                self.scene.zoom(0.35);
                self.record_event(RecordedInput::Zoom {
                    distance_delta: 0.35,
                });
            }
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
            Ok(tick) => {
                println!("Gameplay module {} reloaded at tick {tick}", path.display());
                self.invalidate_temporal();
            }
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

struct Animation {
    started: Option<Instant>,
    elapsed: Duration,
    manually_paused: bool,
    menu_paused: bool,
}

impl Animation {
    fn new(paused: bool) -> Self {
        Self {
            started: (!paused).then(Instant::now),
            elapsed: Duration::ZERO,
            manually_paused: paused,
            menu_paused: false,
        }
    }

    fn elapsed(&self) -> Duration {
        self.elapsed + self.started.map_or(Duration::ZERO, |start| start.elapsed())
    }

    fn toggle(&mut self) {
        self.manually_paused = !self.manually_paused;
        self.sync();
    }

    fn set_menu_paused(&mut self, paused: bool) {
        if self.menu_paused != paused {
            self.menu_paused = paused;
            self.sync();
        }
    }

    fn sync(&mut self) {
        let running = !self.manually_paused && !self.menu_paused;
        if running == self.started.is_some() {
            return;
        }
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
