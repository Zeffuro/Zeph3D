use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use winit::{
    dpi::PhysicalSize,
    event_loop::{ActiveEventLoop, EventLoop},
    keyboard::{KeyCode, PhysicalKey},
    window::{Icon, Window},
};
use zeph_render::{
    PickTarget, Project, SaveSlotAction, SceneRenderer, SceneUiAction,
    action_replay::RuntimeInput as RecordedInput,
    settings::{Upscaling, VSync, WindowMode},
};
use zeph_rhi::{Extent, FrameStatus, ReflexMode, Renderer};

use crate::args::Args;
use crate::audio::LiveAudio;
use crate::camera_path::CameraPath;
use crate::capture::fixed_time;
use crate::input::LiveInput;
use crate::temporal::{History, Sample};
use crate::textures::TextureBudgetExceeded;
use crate::timings::{Mode, Run, Scopes, Timings};

mod camera_orbit;
mod controls;
mod events;
mod frame_log;
#[cfg(windows)]
mod latency;
mod pacing;
mod recording;
mod scene_textures;
mod settings;
mod startup;
mod stats;
mod ui;
mod window;

use camera_orbit::CameraOrbit;
use recording::LiveRecording;
use scene_textures::WindowTextures;

pub(super) struct Player {
    args: Args,
    project: Project,
    window_icon: Icon,
    scene: SceneRenderer,
    camera_path: Option<CameraPath>,
    output: Option<Output>,
    clock: Animation,
    input: LiveInput,
    controls: controls::Controls,
    recording: Option<LiveRecording>,
    settings: Option<settings::Screen>,
    suspended: bool,
    pacer: pacing::Pacer,
    audio: LiveAudio,
    quit_after_cue: Option<Instant>,
    temporal: Option<History>,
    timings: Option<Timings>,
    stats: stats::Stats,
    frame_log: Option<frame_log::Log>,
    presented: u64,
    scene_presented: u32,
    gpu_samples: u64,
    gpu_total_ns: f64,
    error: Option<anyhow::Error>,
    #[cfg(windows)]
    latency: latency::Messages,
}

struct Output {
    ime: ui::ImeState,
    clipboard: ui::Clipboard,
    renderer: Box<dyn Renderer>,
    upscaling: Upscaling,
    presented_upscaling: Option<Upscaling>,
    window: Arc<Window>,
    occluded: bool,
    focused: bool,
    cursor: Option<[f64; 2]>,
    character_orbit: CameraOrbit,
    shift_pressed: bool,
    control_pressed: bool,
    textures: WindowTextures,
}

impl Player {
    pub fn new(args: Args, project: Project, index: usize) -> Result<Self> {
        let (rgba, size) = project
            .branding()
            .read_icon(crate::project_directory(&args.project))?
            .map_or_else(zeph_render::default_branding_icon, |icon| {
                (icon.rgba, icon.size)
            });
        let window_icon = Icon::from_rgba(rgba, size, size).context("Create player window icon")?;
        let camera_path = args
            .camera_path
            .as_deref()
            .map(|path| CameraPath::load(path, &project.scenes[index]))
            .transpose()?;
        if let Some(path) = &camera_path {
            ensure!(
                args.frames
                    .is_some_and(|count| count.get() == path.frame_count()),
                "--frames must match the camera path's {} frames",
                path.frame_count()
            );
        }
        let mut scene = args.make_scene(&project, index)?;
        ui::configure_default(&args, &mut scene);
        let clock = Animation::new(args.paused);
        let mut controls = controls::Controls::load(&args, &project);
        controls.attach(&args, &project, &mut scene)?;
        let input = LiveInput::new(controls.scene_map(&project, &scene), scene.has_duel())?;
        let recording = args
            .record_action_replay
            .as_deref()
            .map(|path| LiveRecording::new(&project, &mut scene, index, path))
            .transpose()?;
        let settings = settings::Screen::for_scene(&args, &project, &mut scene);
        let timings = args.timing_output.as_ref().map(|_| Timings::new(&args));
        if timings.is_some() {
            scene.measure_frame_updates();
        }
        let temporal = History::new(args.graphics.anti_aliasing);
        let stats = stats::Stats::new(args.stats);
        let frame_log = args.frame_log.as_ref().map(|_| frame_log::Log::default());
        let audio = if args.live_audio() {
            LiveAudio::Idle
        } else {
            LiveAudio::Disabled
        };
        Ok(Self {
            args,
            project,
            window_icon,
            scene,
            camera_path,
            clock,
            input,
            controls,
            recording,
            settings,
            suspended: false,
            pacer: pacing::Pacer::default(),
            audio,
            quit_after_cue: None,
            temporal,
            output: None,
            timings,
            stats,
            frame_log,
            presented: 0,
            scene_presented: 0,
            gpu_samples: 0,
            gpu_total_ns: 0.0,
            error: None,
            #[cfg(windows)]
            latency: latency::Messages::default(),
        })
    }

    pub fn run_event_loop(&mut self) -> Result<()> {
        let mut builder = EventLoop::builder();
        #[cfg(windows)]
        if self.args.reflex() != ReflexMode::Off || self.args.upscaling().is_dlss() {
            self.latency.install(&mut builder);
        }
        builder.build()?.run_app(self)?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        self.collect_recorded_menu();
        self.audio.clear();
        let shutdown = self
            .output
            .take()
            .map(|mut output| {
                let adapter = output.renderer.adapter_name().to_owned();
                let driver = output.renderer.driver_info().map(str::to_owned);
                let anti_aliasing = output.renderer.anti_aliasing();
                if let Some(frames) = output.renderer.generated_frames() {
                    println!("Frame Generation report: {frames} generated frames");
                    if let Some(timings) = &mut self.timings {
                        timings.set_generated_frames(frames);
                    }
                }
                if output.renderer.reflex_mode() != ReflexMode::Off
                    && let Some(report) = output.renderer.reflex_report()
                {
                    println!(
                        "Reflex report: {} complete frames, latest {}",
                        report.completed_frames, report.latest_frame
                    );
                }
                output.textures.finish(output.renderer.as_mut())?;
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
            if let Some((log, path)) = self.frame_log.zip(self.args.frame_log.as_ref()) {
                log.write(path, &adapter)?;
            }
            if let Some((timings, path)) =
                self.timings.as_ref().zip(self.args.timing_output.as_ref())
            {
                let mode = if self.args.ascii.is_some() {
                    Mode::PresentedAscii
                } else {
                    Mode::Presented
                };
                timings.write(
                    path,
                    Run {
                        args: &self.args,
                        project: &self.project,
                        scene: self.scene.scene_index(),
                        adapter: &adapter,
                        driver: driver.as_deref(),
                        mode,
                    },
                )?;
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
        if let Some(title) = &self.project.branding().window_title {
            return title.clone();
        }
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

    fn redraw(&mut self, events: &ActiveEventLoop) -> Result<()> {
        let frame_started = Instant::now();
        if self.suspended || !self.pacer.ready(frame_started) {
            return Ok(());
        }
        self.pacer.clear();
        if self.controls.capturing()
            && self.output.as_ref().is_some_and(|output| {
                output.focused && !output.occluded && !output.window.is_minimized().unwrap_or(false)
            })
        {
            let captured = self.controls.poll_pad();
            self.controls.finish(
                captured,
                &self.project,
                &mut self.scene,
                &mut self.input,
                self.clock.elapsed(),
            );
        }
        let output = self.output.as_mut().context("window has no renderer")?;
        if output.occluded || output.window.is_minimized().unwrap_or(false) {
            output.character_orbit = CameraOrbit::Idle;
            if let Some(history) = &mut self.temporal {
                history.invalidate();
            }
            self.audio.pause();
            self.input
                .set_scene_active(&mut self.scene, false, self.clock.elapsed());
            output.renderer.resize(Extent::default());
            self.scene.invalidate_pick_frame();
            ui::clear_pointers(&mut self.scene);
            return Ok(());
        }
        let extent = as_extent(output.window.inner_size());
        output.renderer.resize(extent);
        if !extent.has_area() {
            output.character_orbit = CameraOrbit::Idle;
            if let Some(history) = &mut self.temporal {
                history.invalidate();
            }
            self.audio.pause();
            self.input
                .set_scene_active(&mut self.scene, false, self.clock.elapsed());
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
        let has_input = self.scene.uses_action_input(&self.project);
        if let Some(menu) = self.scene.menu_mut() {
            menu.set_pixel_scale(output.window.scale_factor() as f32);
            menu.layout([extent.width as f32, extent.height as f32], [0.0; 4])?;
        }
        let consumed = self.controls.capturing()
            || (has_input
                && match self.input.route_menu(&mut self.scene) {
                    Ok(consumed) => consumed,
                    Err(error) => {
                        ui::report_error(&output.window, error);
                        true
                    }
                });
        let cursor = output
            .cursor
            .filter(|_| output.focused && !self.controls.capturing());
        self.scene.update_visual_pointer(extent, cursor);
        self.scene.dispatch_gameplay_ui_actions()?;
        let played_cue = self.audio.button_sounds(&self.project, &mut self.scene);
        let actions = self
            .scene
            .menu_mut()
            .map_or_else(Vec::new, |menu| menu.drain_host_actions());
        if let Some(action) = actions.iter().find_map(|(layer, id)| {
            SceneUiAction::active(id.as_str(), *layer, self.scene.menu()?.ui().layer())
        }) {
            output.character_orbit = CameraOrbit::Idle;
            if let Some(index) = action.destination(&self.project, self.scene.scene_index())? {
                return self.switch_scene(index);
            }
            if played_cue {
                self.quit_after_cue = Some(Instant::now() + Duration::from_millis(2200));
                self.audio.pause();
            } else {
                events.exit();
            }
            return Ok(());
        }
        if self.args.interactive_settings()
            && let Some(action) = actions.iter().find_map(|(layer, id)| {
                SaveSlotAction::active(id.as_str(), *layer, self.scene.menu()?.ui().layer())
            })
        {
            let result = crate::preferences::config_directory()
                .context("Game save directory is unavailable")
                .and_then(|root| {
                    self.scene
                        .apply_save_slot(&self.project, &root.join("gameplay-saves"), action)
                });
            match result {
                Ok(()) => match action {
                    SaveSlotAction::Save(slot) => println!("Saved slot {slot}"),
                    SaveSlotAction::Load(slot) => println!("Loaded slot {slot}"),
                },
                Err(error) => ui::report_error(&output.window, error),
            }
        }
        if let Some(settings) = &mut self.settings {
            settings.update(
                &actions,
                &mut self.args,
                &self.project,
                &mut self.scene,
                output,
                Instant::now(),
            )?;
            if extent != as_extent(output.window.inner_size()) {
                output.window.request_redraw();
                return Ok(());
            }
        }
        self.controls.update(
            &actions,
            &self.project,
            &mut self.scene,
            &mut self.input,
            self.clock.elapsed(),
        )?;
        if self.controls.capturing()
            || self
                .scene
                .menu()
                .is_some_and(zeph_ui::menu::Menu::captures_gameplay)
        {
            output.character_orbit = CameraOrbit::Idle;
        }
        #[cfg(not(windows))]
        let latency = Default::default();
        #[cfg(windows)]
        let latency = self.latency.take();
        output.renderer.begin_latency_frame(latency)?;
        let menu = self.scene.menu();
        let vsync = self
            .settings
            .as_ref()
            .and_then(settings::Screen::trial_vsync)
            .unwrap_or_else(|| self.args.vsync());
        output.renderer.set_vsync(vsync == VSync::On);
        let menu_paused = menu.is_some_and(|menu| menu.is_paused());
        output.renderer.set_frame_generation_allowed(
            !menu.is_some_and(|menu| menu.ui().layer() != zeph_ui::Layer::Hud),
        );
        let pause_time = self
            .scene
            .requires_input_tick_simulation()
            .then(|| self.scene.simulation_elapsed());
        self.clock.set_menu_paused(menu_paused, pause_time);
        let live = self.args.frames.is_none()
            && self.camera_path.is_none()
            && self.clock.started.is_some();
        output.character_orbit.sync_lock(
            &output.window,
            live && output.focused
                && !self.controls.capturing()
                && CameraOrbit::pointer_free(menu)
                && self.scene.camera_auto_capture(&self.project),
        );
        if output.character_orbit.grabbed() {
            output.cursor = None;
        }
        let camera = self
            .camera_path
            .as_ref()
            .map(|path| path.pose(self.scene_presented));
        let mut time =
            if camera.is_some() || (self.args.frames.is_some() && self.clock.started.is_some()) {
                fixed_time(u64::from(self.scene_presented))
            } else {
                self.clock.elapsed()
            };
        let scene = self.scene.scene_index();
        let fixed_pose = self.recording.is_some() || camera.is_some();
        let camera_time = time;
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
        let started = (self.timings.is_some() || self.stats.enabled).then(Instant::now);
        self.input.steps = 0;
        let mut prep = Duration::ZERO;
        if has_input && !fixed_pose {
            time = self
                .input
                .advance(&mut self.scene, time, consumed || menu_paused)?;
        } else if camera.is_some()
            && self.recording.is_none()
            && self.scene.requires_synchronized_actor_ticks()
            && self.scene.simulation_elapsed() < time
        {
            self.scene.apply_input(&Default::default())?;
            self.scene.advance_simulation(time)?;
        }
        if live && !fixed_pose {
            self.scene.sample_live_camera(Some(camera_time));
        }
        let fixed_pose = fixed_pose || self.scene.requires_synchronized_actor_ticks();
        self.audio.update(
            &self.project.scenes[scene],
            time,
            self.clock.started.is_some(),
        );
        let prepare_start = self.timings.as_ref().map(|_| Instant::now());
        let mut scene_prepare = Duration::ZERO;
        let mut before_draw = |frame: zeph_rhi::Frame<'_>| {
            if self.stats.enabled {
                prep = started.unwrap().elapsed();
            }
            if let Some((timings, prepare_start)) = self.timings.as_mut().zip(prepare_start) {
                scene_prepare = prepare_start.elapsed();
                timings.observe_frame(frame);
            }
        };
        let status = if let Some(history) = &mut self.temporal {
            history.draw(
                &mut self.scene,
                &self.project,
                &output.textures.cache,
                Sample {
                    extent,
                    time,
                    fixed_pose,
                    camera,
                },
                |frame, input, continuous| {
                    before_draw(frame);
                    output.renderer.draw_with_temporal(frame, input, continuous)
                },
            )?
        } else {
            let sprite = self.project.scenes[scene].texture_id();
            let frame = if let Some(camera) = camera {
                self.scene
                    .frame_at_current_pose_with_camera(&self.project, extent, time, camera)?
            } else if fixed_pose {
                self.scene
                    .frame_at_current_pose(&self.project, extent, time)?
            } else {
                self.scene.frame(&self.project, extent, time)?
            };
            output
                .textures
                .update(&frame, extent, output.renderer.as_mut())?;
            frame.with_textures(&output.textures.cache, sprite, |frame| {
                before_draw(frame);
                output.renderer.draw(frame)
            })?
        };
        output.ime.sync(
            &output.window,
            self.scene.menu(),
            has_input && !self.project.scenes[scene].uses_shaped_ui_font(),
        );
        if let FrameStatus::Presented { gpu_ns } = status {
            if let Some(settings) = &mut self.settings {
                settings.mark_presented(&output.window, extent, output.renderer.vsync_enabled());
            }
            let presented_at = started.map(|_| Instant::now());
            if let Some(log) = self.frame_log.as_mut() {
                log.present(
                    presented_at.unwrap_or_else(Instant::now),
                    scene,
                    self.input.steps,
                    output.focused,
                );
            }
            if self.stats.enabled {
                self.stats.record(presented_at.unwrap(), prep, gpu_ns);
            }
            if self.temporal.is_some()
                && self.scene_presented == 0
                && output.upscaling == Upscaling::Off
            {
                crate::offscreen::report_anti_aliasing(
                    self.args.graphics.anti_aliasing,
                    output.renderer.anti_aliasing(),
                );
            }
            let upscaling = if output.renderer.upscaling_active() {
                output.upscaling
            } else {
                Upscaling::Off
            };
            let requested_upscaling = self.args.upscaling();
            if requested_upscaling.is_xess() && output.presented_upscaling != Some(upscaling) {
                println!(
                    "Upscaling requested={} effective={}",
                    requested_upscaling.as_str(),
                    upscaling.as_str()
                );
                output.presented_upscaling = Some(upscaling);
            }
            if let Some((timings, started)) = self.timings.as_mut().zip(started) {
                timings.observe_upscaling(upscaling)?;
                let presented_at = presented_at.unwrap();
                let mut scopes = Scopes::scene(
                    prepare_start.unwrap().duration_since(started),
                    scene_prepare,
                    self.scene.frame_update_time().unwrap_or_default(),
                )?;
                if let Some(lighting) = output.renderer.presented_lighting_timings() {
                    scopes.record_lighting(lighting);
                }
                let window_mode = if output.window.fullscreen().is_some() {
                    WindowMode::Borderless
                } else {
                    WindowMode::Windowed
                };
                timings.record(
                    extent,
                    output.renderer.anti_aliasing(),
                    presented_at.duration_since(started),
                    gpu_ns,
                    scopes,
                    Some((presented_at, window_mode)),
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
            self.pacer.schedule(frame_started, self.args.frame_limit());
            if self.pacer.ready(Instant::now()) {
                output.window.request_redraw();
            }
        }
        Ok(())
    }

    fn switch_scene(&mut self, index: usize) -> Result<()> {
        if self.timings.is_some()
            || self
                .settings
                .as_ref()
                .is_some_and(settings::Screen::has_trial)
        {
            return Ok(());
        }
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
        let mut next = next?;
        let input = LiveInput::new(
            self.controls.scene_map(&self.project, &next),
            next.has_duel(),
        )?;
        next.continue_gameplay_from(&self.scene);
        if let Some(output) = &mut self.output
            && self.args.texture_mip_budget_mib.is_none()
        {
            output.textures.prepare_next(
                &self.args,
                &self.project,
                &next,
                output.renderer.as_mut(),
            )?;
        } else if let Some(output) = &mut self.output {
            let renderer = output.renderer.as_mut();
            output.textures.release(renderer)?;
            match WindowTextures::prepare(&self.args, &self.project, &next, renderer) {
                Ok(textures) => output.textures = textures,
                Err(error) if error.is::<TextureBudgetExceeded>() => {
                    output.textures =
                        WindowTextures::prepare(&self.args, &self.project, &self.scene, renderer)?;
                    let id = &self.project.scenes[index].id;
                    eprintln!("Scene switch to {id} canceled: {error:#}");
                    output.window.request_redraw();
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
        self.controls.attach(&self.args, &self.project, &mut next)?;
        self.scene = next;
        self.settings = settings::Screen::for_scene(&self.args, &self.project, &mut self.scene);
        self.invalidate_temporal();
        self.input = input;
        ui::configure_default(&self.args, &mut self.scene);
        self.scene_presented = 0;
        if let Some(log) = &mut self.frame_log {
            log.interrupt();
        }
        self.stats.reset();
        self.audio
            .select(&self.project, &self.project.scenes[index]);
        self.clock = Animation::new(self.clock.manually_paused);
        self.refresh_input();
        let title = self.title();
        if let Some(output) = &mut self.output {
            output.character_orbit = CameraOrbit::Idle;
            output.window.set_title(&title);
            output.window.request_redraw();
        }
        Ok(())
    }

    fn uses_action_input(&self) -> bool {
        self.scene.uses_action_input(&self.project)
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
        self.input
            .set_scene_active(&mut self.scene, active, self.clock.elapsed());
        if !active {
            self.controls.cancel();
            ui::clear_pointers(&mut self.scene);
        }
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
                    if let Some(output) = &mut self.output {
                        output.character_orbit = CameraOrbit::Idle;
                    }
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
        if let Some(output) = &mut self.output {
            output.character_orbit = CameraOrbit::Idle;
        }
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

    fn set_menu_paused(&mut self, paused: bool, simulated: Option<Duration>) {
        if self.menu_paused != paused {
            self.menu_paused = paused;
            self.sync();
            if paused && let Some(elapsed) = simulated {
                self.elapsed = elapsed;
            }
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
