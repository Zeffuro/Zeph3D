use std::{ffi::OsString, num::NonZeroU32, path::PathBuf};

use anyhow::{Context, Result, bail, ensure};
use zeph_render::{LightingEnvironment, LightingOverrides, LightingView, Project, SceneRenderer};
use zeph_rhi::{AntiAliasing, Extent, Options, ascii};

pub(super) const HELP: &str = "Zeph3D Player

  --project PATH         Project directory or manifest (default projects/showcase)
  --list-scenes          List the project's scene IDs and exit
  --check-project        Check all scenes without a window or audio device
  --animation-events TICKS  Report animation events as JSON after 0 to 36000 fixed updates (requires --scene)
  --input-replay PATH    Replay physical events or recorded action frames without a window (requires --scene)
  --record-action-replay PATH  Record interactive play or normalize a physical input trace (requires --scene)
  --ui-settings PATH    Load and save runtime UI preferences at this path
  --smoke-all            Present all scenes in one window (12 frames per scene by default)
  --capture FILE.png     Render one scene to PNG without opening a window
  --capture-all DIR      Render all scenes to PNGs in a new directory
  --capture-sequence DIR Render a --camera-path to numbered PNGs at 60 FPS
  --camera-path FILE     Use a JSON camera path for sequence capture or headless timing
  --capture-audio FILE.wav  Mix 3 seconds of a scene to a WAV (requires --scene)
  --overview             Include a labeled thumbnail sheet with --capture-all
  --capture-tick N       Capture after N fixed updates (0 to 3600, default 0)
  --capture-size WxH     Image capture size (default 960x600, maximum 4096 per side)
  --size WxH             Window or headless benchmark size in pixels
  --ascii                Render colored ASCII glyphs in live playback or PNG captures
  --ascii-depth          Choose glyphs by camera depth, using scene color as ink
  --debug-colliders      Start physics scenes with collider outlines
  --lighting-view MODE   lit|shadow|normals|linear|environment|local_lights|local_shadows|fog|bloom|ungraded|ao|depth|cascades
  --environment PRESET   studio|courtyard for HDR lighting
  --exposure EV          HDR exposure from -8 to 8
  --scene ID             Select a scene from the project
  --backend vulkan|wgpu  Renderer (offscreen defaults to wgpu, Windows/Linux presentation to Vulkan)
  --aa off|msaa4x|fxaa|taa  Anti-aliasing (default off, taa uses wgpu)
  --ray-shadows          Try hybrid spot shadows in offscreen Temporal AA
  --paused               Start with animation paused
  --mute                 Disable live audio
  --frames COUNT         Render COUNT frames per scene at fixed steps and exit
  --headless             Time a fixed-step scene without a window or color readback
  --gpu-timing           Measure GPU frame passes or the passes of one HDR capture
  --stats                Show live performance statistics on startup (F3 toggles)
  --timings-json FILE    Save per-frame samples (requires --frames and --gpu-timing)
  --texture-rgba8        Use RGBA8 when uploading Basis textures
  --validation           Enable the backend's graphics validation where available
  --help                 Show this help

  Tab cycles scenes. Space pauses animation. Arrows orbit, +/- zoom, and I changes projection.
  D toggles collider outlines. R restarts the scene. Left click selects an object in the hybrid scene.
  In HDR lighting, L cycles views, E switches the environment, and [ / ] adjust exposure.
  In the input scene, WASD or arrows move and R resets with the default bindings.
  Drag a finger away from its starting point to move, and lift to stop.
  In Runtime UI Workshop, Escape opens the pause menu or goes back. Enter selects.
  Escape closes the player in other scenes.";

#[cfg(all(feature = "gameplay-reload", debug_assertions))]
pub(super) const GAMEPLAY_HELP: &str = "  --gameplay-module PATH  Load a trusted native module for --scene gameplay-reload.\n  F5 reloads the module during interactive play.";

#[cfg(feature = "tracy")]
pub(super) const TRACY_HELP: &str =
    "  --tracy-wait-ms MS     Wait up to MS for a local Tracy collector (1 to 30000)";

#[derive(Clone, Copy)]
pub(super) enum Backend {
    Vulkan,
    Wgpu,
}

pub(super) enum Capture {
    Scene(PathBuf),
    All(PathBuf),
    Sequence(PathBuf),
    Audio(PathBuf),
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Vulkan => "Vulkan",
            Self::Wgpu => "wgpu",
        }
    }
}

pub(super) struct Args {
    pub backend: Backend,
    pub project: PathBuf,
    pub scene: Option<String>,
    pub list_scenes: bool,
    pub check_project: bool,
    pub animation_events: Option<u32>,
    pub input_replay: Option<PathBuf>,
    pub record_action_replay: Option<PathBuf>,
    pub ui_settings: Option<PathBuf>,
    pub smoke_all: bool,
    pub headless: bool,
    pub capture: Option<Capture>,
    pub camera_path: Option<PathBuf>,
    pub overview: bool,
    pub capture_tick: Option<u32>,
    pub capture_size: Option<Extent>,
    pub render_size: Option<Extent>,
    pub ascii: Option<ascii::Source>,
    pub collider_debug: bool,
    pub paused: bool,
    pub mute: bool,
    pub frames: Option<NonZeroU32>,
    pub graphics: Options,
    pub ray_shadows: bool,
    pub stats: bool,
    pub timing_output: Option<PathBuf>,
    pub texture_rgba8: bool,
    pub lighting: LightingOverrides,
    #[cfg(feature = "tracy")]
    pub tracy_wait_ms: Option<u32>,
    #[cfg(all(feature = "gameplay-reload", debug_assertions))]
    gameplay_module: Option<PathBuf>,
}

impl Args {
    pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        let mut backend_requested = false;
        let mut aa_requested = false;
        let mut animation_events_conflict = None;
        let mut options = Self {
            backend: if cfg!(any(target_os = "windows", target_os = "linux")) {
                Backend::Vulkan
            } else {
                Backend::Wgpu
            },
            project: default_project(),
            scene: None,
            list_scenes: false,
            check_project: false,
            animation_events: None,
            input_replay: None,
            record_action_replay: None,
            ui_settings: None,
            smoke_all: false,
            headless: false,
            capture: None,
            camera_path: None,
            overview: false,
            capture_tick: None,
            capture_size: None,
            render_size: None,
            ascii: None,
            collider_debug: false,
            paused: false,
            mute: false,
            frames: None,
            graphics: Options::default(),
            ray_shadows: false,
            stats: false,
            timing_output: None,
            texture_rgba8: false,
            lighting: LightingOverrides::default(),
            #[cfg(feature = "tracy")]
            tracy_wait_ms: None,
            #[cfg(all(feature = "gameplay-reload", debug_assertions))]
            gameplay_module: None,
        };
        while let Some(flag) = args.next() {
            let mut value = || {
                args.next()
                    .with_context(|| format!("missing value for {}", flag.to_string_lossy()))
            };
            match flag.to_str() {
                Some("--backend") => {
                    backend_requested = true;
                    options.backend = match value()?.to_str() {
                        Some("vulkan") => Backend::Vulkan,
                        Some("wgpu") => Backend::Wgpu,
                        _ => bail!("--backend expects vulkan or wgpu"),
                    };
                }
                Some("--project") => options.project = PathBuf::from(value()?),
                Some("--scene") => {
                    options.scene = Some(value()?.into_string().ok().context("invalid scene ID")?)
                }
                Some("--gameplay-module") => {
                    #[cfg(all(feature = "gameplay-reload", debug_assertions))]
                    {
                        ensure!(
                            options.gameplay_module.is_none(),
                            "specify --gameplay-module once"
                        );
                        let path = PathBuf::from(value()?);
                        ensure!(
                            !path.as_os_str().is_empty(),
                            "--gameplay-module needs a path"
                        );
                        options.gameplay_module = Some(path);
                    }
                    #[cfg(not(all(feature = "gameplay-reload", debug_assertions)))]
                    bail!(
                        "--gameplay-module requires a debug build with the gameplay-reload feature"
                    );
                }
                Some("--list-scenes") => options.list_scenes = true,
                Some("--check-project") => options.check_project = true,
                Some("--animation-events") => {
                    ensure!(
                        options.animation_events.is_none(),
                        "specify --animation-events once"
                    );
                    options.animation_events = Some(
                        value()?
                            .to_str()
                            .and_then(|v| v.parse::<u32>().ok())
                            .filter(|&v| v <= 36_000)
                            .context("--animation-events expects an integer from 0 to 36000")?,
                    );
                }
                Some("--input-replay") => {
                    ensure!(
                        options.input_replay.is_none(),
                        "specify --input-replay once"
                    );
                    options.input_replay = Some(value()?.into());
                }
                Some("--record-action-replay") => {
                    ensure!(
                        options.record_action_replay.is_none(),
                        "specify --record-action-replay once"
                    );
                    options.record_action_replay = Some(value()?.into());
                }
                Some("--ui-settings") => {
                    ensure!(options.ui_settings.is_none(), "specify --ui-settings once");
                    options.ui_settings = Some(value()?.into());
                }
                Some("--smoke-all") => options.smoke_all = true,
                Some("--headless") => options.headless = true,
                Some("--capture") if options.capture.is_none() => {
                    let path = PathBuf::from(value()?);
                    ensure!(
                        path.extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("png")),
                        "--capture expects a PNG path"
                    );
                    options.capture = Some(Capture::Scene(path));
                }
                Some("--capture-all") if options.capture.is_none() => {
                    options.capture = Some(Capture::All(value()?.into()))
                }
                Some("--capture-sequence") if options.capture.is_none() => {
                    options.capture = Some(Capture::Sequence(value()?.into()))
                }
                Some("--capture-audio") if options.capture.is_none() => {
                    let path = PathBuf::from(value()?);
                    ensure!(
                        path.extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav")),
                        "--capture-audio expects a WAV path"
                    );
                    options.capture = Some(Capture::Audio(path));
                }
                Some("--capture" | "--capture-all" | "--capture-sequence" | "--capture-audio") => {
                    bail!("select one capture destination")
                }
                Some("--camera-path") => {
                    ensure!(options.camera_path.is_none(), "specify --camera-path once");
                    options.camera_path = Some(value()?.into());
                }
                Some("--overview") => options.overview = true,
                Some("--capture-tick") => {
                    options.capture_tick = Some(
                        value()?
                            .to_str()
                            .and_then(|v| v.parse::<u32>().ok())
                            .filter(|&v| v <= 3600)
                            .context("--capture-tick expects an integer from 0 to 3600")?,
                    );
                }
                Some(flag_name @ ("--capture-size" | "--size")) => {
                    let size = value()?;
                    let dimensions = size.to_str().and_then(|size| size.split_once('x'));
                    let parse =
                        |value: &str| value.parse::<u32>().ok().filter(|v| (1..=4096).contains(v));
                    let (width, height) = dimensions
                        .and_then(|(width, height)| Some((parse(width)?, parse(height)?)))
                        .with_context(|| {
                            format!("{flag_name} expects WxH with dimensions from 1 to 4096")
                        })?;
                    let size = Some(Extent { width, height });
                    if flag_name == "--size" {
                        options.render_size = size;
                    } else {
                        options.capture_size = size;
                    }
                }
                Some("--ascii") => options.ascii = Some(ascii::Source::Color),
                Some("--ascii-depth") => options.ascii = Some(ascii::Source::Depth),
                Some("--debug-colliders") => options.collider_debug = true,
                Some("--lighting-view") => {
                    options.lighting.view = Some(match value()?.to_str() {
                        Some("lit") => LightingView::Lit,
                        Some("shadow") => LightingView::Shadow,
                        Some("normals") => LightingView::Normals,
                        Some("linear") => LightingView::Linear,
                        Some("environment") => LightingView::Environment,
                        Some("local_lights") => LightingView::LocalLights,
                        Some("local_shadows") => LightingView::LocalShadows,
                        Some("fog") => LightingView::Fog,
                        Some("bloom") => LightingView::Bloom,
                        Some("ungraded") => LightingView::Ungraded,
                        Some("ao") => LightingView::AmbientOcclusion,
                        Some("depth") => LightingView::LinearDepth,
                        Some("cascades") => LightingView::ShadowCascades,
                        _ => bail!(
                            "--lighting-view expects lit, shadow, normals, linear, environment, local_lights, local_shadows, fog, bloom, ungraded, ao, depth, or cascades"
                        ),
                    });
                }
                Some("--environment") => {
                    options.lighting.environment = Some(match value()?.to_str() {
                        Some("studio") => LightingEnvironment::Studio,
                        Some("courtyard") => LightingEnvironment::Courtyard,
                        _ => bail!("--environment expects studio or courtyard"),
                    });
                }
                Some("--exposure") => {
                    options.lighting.exposure_ev = Some(
                        value()?
                            .to_str()
                            .and_then(|v| v.parse::<f32>().ok())
                            .filter(|value| (-8.0..=8.0).contains(value))
                            .context("--exposure expects an EV value from -8 to 8")?,
                    );
                }
                Some("--paused") => options.paused = true,
                Some("--mute") => options.mute = true,
                Some("--frames") => {
                    options.frames = Some(
                        value()?
                            .to_str()
                            .and_then(|value| value.parse().ok())
                            .context("--frames expects a positive integer")?,
                    );
                }
                Some("--aa") => {
                    ensure!(!aa_requested, "duplicate --aa");
                    aa_requested = true;
                    options.graphics.anti_aliasing = value()?
                        .to_str()
                        .and_then(|mode| mode.parse::<AntiAliasing>().ok())
                        .context("--aa expects off, msaa4x, fxaa or taa")?;
                }
                Some("--gpu-timing") => options.graphics.gpu_timing = true,
                Some("--ray-shadows") => options.ray_shadows = true,
                Some("--stats") => options.stats = true,
                Some("--tracy-wait-ms") => {
                    #[cfg(feature = "tracy")]
                    {
                        options.tracy_wait_ms = Some(
                            value()?
                                .to_str()
                                .and_then(|value| value.parse::<u32>().ok())
                                .filter(|value| (1..=30_000).contains(value))
                                .context("--tracy-wait-ms expects an integer from 1 to 30000")?,
                        );
                    }
                    #[cfg(not(feature = "tracy"))]
                    bail!("--tracy-wait-ms requires a build with the tracy feature");
                }
                Some("--timings-json") => options.timing_output = Some(PathBuf::from(value()?)),
                Some("--texture-rgba8") => options.texture_rgba8 = true,
                Some("--validation") => options.graphics.validation = true,
                Some("--help" | "-h") => return Ok(None),
                _ => bail!("unknown argument {:?}. See --help.", flag),
            }
            if !matches!(
                flag.to_str(),
                Some("--animation-events" | "--project" | "--scene")
            ) {
                animation_events_conflict.get_or_insert(flag);
            }
        }
        if options.animation_events.is_some() {
            ensure!(
                options.scene.is_some(),
                "--animation-events requires --scene"
            );
            if let Some(flag) = animation_events_conflict {
                bail!(
                    "--animation-events cannot be combined with {}",
                    flag.display()
                );
            }
            return Ok(Some(options));
        }
        ensure!(
            !options.overview || matches!(options.capture, Some(Capture::All(_))),
            "--overview requires --capture-all"
        );
        if matches!(options.capture, Some(Capture::Sequence(_))) {
            ensure!(
                options.camera_path.is_some()
                    && options.capture_tick.is_none()
                    && options.ascii.is_none()
                    && options.input_replay.is_none()
                    && options.record_action_replay.is_none()
                    && !options.headless,
                "--capture-sequence requires --camera-path and uses its own ticks and graphics output"
            );
        } else {
            ensure!(
                options.camera_path.is_none() || options.headless,
                "--camera-path requires --capture-sequence or --headless"
            );
        }
        if options.record_action_replay.is_some() {
            ensure!(
                options.scene.is_some(),
                "--record-action-replay requires --scene"
            );
            ensure!(
                !options.list_scenes
                    && !options.check_project
                    && !options.smoke_all
                    && !options.headless
                    && (options.capture.is_none() || options.input_replay.is_some()),
                "--record-action-replay requires interactive play or a physical input replay"
            );
        }
        if options.input_replay.is_some() {
            ensure!(options.scene.is_some(), "--input-replay requires --scene");
            ensure!(
                !options.list_scenes
                    && !options.check_project
                    && !options.smoke_all
                    && !options.headless
                    && !options.paused
                    && options.frames.is_none()
                    && options.capture_tick.is_none()
                    && !matches!(options.capture, Some(Capture::All(_) | Capture::Audio(_))),
                "--input-replay runs its own fixed ticks and supports one optional --capture"
            );
            ensure!(
                options.capture.is_some()
                    || !(backend_requested
                        || aa_requested
                        || options.graphics.gpu_timing
                        || options.graphics.validation
                        || options.texture_rgba8
                        || options.collider_debug
                        || !options.lighting.is_empty()),
                "graphics options with --input-replay require --capture"
            );
        }
        if let Some(capture) = &options.capture {
            ensure!(
                options.graphics.anti_aliasing != AntiAliasing::Taa
                    || !options.graphics.gpu_timing
                    || matches!(capture, Capture::Audio(_)),
                "--aa taa cannot be combined with --gpu-timing for image captures. Use --headless for Temporal AA timing."
            );
            ensure!(
                !options.list_scenes
                    && !options.check_project
                    && !options.smoke_all
                    && options.frames.is_none()
                    && !options.paused
                    && options.timing_output.is_none()
                    && (!options.graphics.gpu_timing || matches!(capture, Capture::Scene(_))),
                "headless capture has its own fixed-tick and output options"
            );
            ensure!(
                !matches!(capture, Capture::All(_)) || options.scene.is_none(),
                "--capture-all covers every scene"
            );
            if matches!(capture, Capture::Audio(_)) {
                ensure!(options.scene.is_some(), "--capture-audio requires --scene");
                ensure!(
                    !backend_requested
                        && !aa_requested
                        && options.ascii.is_none()
                        && options.capture_tick.is_none()
                        && options.capture_size.is_none()
                        && !options.graphics.validation
                        && !options.collider_debug
                        && !options.texture_rgba8,
                    "--capture-audio uses a fixed audio mix without graphics options"
                );
            } else if !backend_requested {
                options.backend = Backend::Wgpu;
            }
        } else {
            ensure!(
                options.capture_tick.is_none() && options.capture_size.is_none(),
                "--capture-tick and --capture-size require a capture destination"
            );
            if options.ascii.is_some() {
                ensure!(
                    !options.check_project
                        && !options.list_scenes
                        && !options.headless
                        && options.input_replay.is_none(),
                    "ASCII modes require live playback or an image capture"
                );
                ensure!(
                    options.graphics.anti_aliasing != AntiAliasing::Taa,
                    "live ASCII uses spatial anti-aliasing. Choose --aa off, msaa4x, or fxaa."
                );
                if !backend_requested {
                    options.backend = Backend::Wgpu;
                }
            }
        }
        if options.ascii == Some(ascii::Source::Color)
            && let Some(size) = options.capture_size
        {
            ensure!(
                size.width.is_multiple_of(ascii::CELL_WIDTH)
                    && size.height.is_multiple_of(ascii::CELL_HEIGHT),
                "ASCII color captures require whole glyph cells (8x10 pixels)"
            );
        }
        if options.ascii == Some(ascii::Source::Depth) && options.capture.is_some() {
            ensure!(
                options.graphics.anti_aliasing != AntiAliasing::Taa && !options.graphics.gpu_timing,
                "--ascii-depth captures use spatial anti-aliasing without per-pass GPU timings"
            );
        }
        ensure!(
            options.lighting.is_empty()
                || !(options.list_scenes
                    || options.check_project
                    || options.smoke_all
                    || matches!(options.capture, Some(Capture::Audio(_)))),
            "lighting options require interactive playback or image capture"
        );
        if options.check_project || options.smoke_all {
            ensure!(
                options.scene.is_none()
                    && !options.list_scenes
                    && !(options.check_project && options.smoke_all),
                "use one of --check-project, --smoke-all, --scene, or --list-scenes"
            );
        }
        if options.check_project {
            ensure!(
                !backend_requested
                    && !aa_requested
                    && options.frames.is_none()
                    && !options.paused
                    && !options.graphics.gpu_timing
                    && !options.graphics.validation
                    && !options.texture_rgba8
                    && !options.collider_debug
                    && options.timing_output.is_none(),
                "--check-project runs without graphics options or frame counts"
            );
        }
        if options.smoke_all {
            ensure!(
                options.timing_output.is_none(),
                "--timings-json requires a single scene"
            );
            options.frames.get_or_insert(NonZeroU32::new(12).unwrap());
        }
        ensure!(
            !aa_requested || !options.list_scenes,
            "--aa requires rendering a scene"
        );
        ensure!(
            options.timing_output.is_none()
                || (options.frames.is_some() && options.graphics.gpu_timing),
            "--timings-json requires --frames and --gpu-timing"
        );
        if options.headless {
            ensure!(
                !options.check_project
                    && !options.list_scenes
                    && !options.smoke_all
                    && options.capture.is_none()
                    && !options.paused,
                "--headless requires a running single scene"
            );
            ensure!(
                options.scene.is_some()
                    && options.frames.is_some()
                    && options.graphics.gpu_timing
                    && options.timing_output.is_some(),
                "--headless requires --scene, --frames, --gpu-timing and --timings-json"
            );
            if !backend_requested {
                options.backend = Backend::Wgpu;
            }
        }
        if options.graphics.anti_aliasing == AntiAliasing::Taa {
            ensure!(
                !backend_requested || matches!(options.backend, Backend::Wgpu),
                "--aa taa requires --backend wgpu. To use the Vulkan API through wgpu, set WGPU_BACKEND=vulkan."
            );
            options.backend = Backend::Wgpu;
        }
        if options.ray_shadows {
            ensure!(
                options.graphics.anti_aliasing == AntiAliasing::Taa
                    && options.ascii.is_none()
                    && (options.headless
                        || matches!(
                            options.capture,
                            Some(Capture::Scene(_) | Capture::Sequence(_))
                        )),
                "--ray-shadows requires --aa taa and an offscreen scene capture, sequence, or benchmark"
            );
        }
        let render = !options.list_scenes
            && !options.check_project
            && options.capture.is_none()
            && options.animation_events.is_none()
            && options.input_replay.is_none();
        ensure!(
            !options.stats || (render && !options.headless),
            "--stats requires a player window"
        );
        ensure!(
            options.render_size.is_none() || render,
            "--size requires a player window or headless benchmark"
        );
        #[cfg(all(feature = "gameplay-reload", debug_assertions))]
        if options.gameplay_module.is_some() {
            ensure!(
                options.scene.as_deref() == Some("gameplay-reload")
                    && !options.list_scenes
                    && options.input_replay.is_none()
                    && !matches!(options.capture, Some(Capture::All(_) | Capture::Audio(_))),
                "--gameplay-module requires --scene gameplay-reload and interactive play or single-scene image capture"
            );
        }
        Ok(Some(options))
    }

    pub fn live_audio(&self) -> bool {
        !self.mute && self.frames.is_none() && !self.graphics.gpu_timing
    }

    pub fn make_scene(&self, project: &Project, index: usize) -> Result<SceneRenderer> {
        let mut scene = SceneRenderer::new(project, index)?;
        if let Some((menu, path)) = scene.menu_mut().zip(self.ui_settings.as_ref()) {
            menu.configure(path.clone())?;
        }
        #[cfg(all(feature = "gameplay-reload", debug_assertions))]
        if let Some(path) = self.gameplay_path(&project.scenes[index].id) {
            // The dev flag is an explicit opt-in to trusted native code.
            unsafe { scene.reload_gameplay(path) }
                .with_context(|| format!("load gameplay module {}", path.display()))?;
            println!("Gameplay module {} loaded at tick 0", path.display());
        }
        if self.collider_debug {
            scene.toggle_collider_debug();
        }
        if project.scenes[index].is_lighting() {
            scene.configure_lighting(self.lighting)?;
        }
        Ok(scene)
    }

    #[cfg(all(feature = "gameplay-reload", debug_assertions))]
    pub fn gameplay_path(&self, scene_id: &str) -> Option<&std::path::Path> {
        if scene_id == "gameplay-reload" {
            self.gameplay_module.as_deref()
        } else {
            None
        }
    }
}

fn default_project() -> PathBuf {
    if let Ok(executable) = std::env::current_exe()
        && let Some(directory) = executable.parent()
        && directory.join("project.json").is_file()
    {
        return directory.to_owned();
    }
    PathBuf::from("projects/showcase")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_size_is_available_for_windows_and_headless_timing() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        let expected = Some(Extent {
            width: 2560,
            height: 1377,
        });
        assert_eq!(
            parse(&["--size", "2560x1377"])?.unwrap().render_size,
            expected
        );
        assert_eq!(
            parse(&[
                "--headless",
                "--scene",
                "cube",
                "--frames",
                "1",
                "--gpu-timing",
                "--timings-json",
                "timing.json",
                "--size",
                "2560x1377"
            ])?
            .unwrap()
            .render_size,
            expected,
        );
        assert!(parse(&["--capture", "frame.png", "--size", "2560x1377"]).is_err());
        assert!(parse(&["--size", "4097x600"]).is_err());
        Ok(())
    }

    #[test]
    fn animation_events_require_a_scene_and_bounded_tick_count() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        for (ticks, expected) in [("0", 0), ("36000", 36_000)] {
            let args = parse(&[
                "--project",
                "project.json",
                "--animation-events",
                ticks,
                "--scene",
                "signal-arm",
            ])?
            .unwrap();
            assert_eq!(args.animation_events, Some(expected));
            assert_eq!(args.project, PathBuf::from("project.json"));
            assert_eq!(args.scene.as_deref(), Some("signal-arm"));
        }
        assert!(parse(&["--animation-events", "0"]).is_err());
        assert!(parse(&["--scene", "signal-arm", "--animation-events"]).is_err());
        for ticks in ["-1", "36001", "1.5"] {
            assert!(parse(&["--scene", "signal-arm", "--animation-events", ticks]).is_err());
        }
        Ok(())
    }

    #[test]
    fn animation_events_reject_other_modes_and_their_options() {
        let flags = ["--scene", "signal-arm", "--animation-events", "4"];
        for conflict in [
            &["--list-scenes"][..],
            &["--check-project"],
            &["--smoke-all"],
            &["--headless"],
            &["--paused"],
            &["--mute"],
            &["--frames", "2"],
            &["--input-replay", "events.json"],
            &["--ui-settings", "settings.json"],
            &["--capture", "image.png"],
            &["--capture-all", "out"],
            &["--capture-audio", "sound.wav"],
            &["--capture-tick", "0"],
            &["--gpu-timing"],
            &["--timings-json", "timings.json"],
            &["--backend", "wgpu"],
            &["--aa", "off"],
            &["--animation-events", "2"],
        ] {
            for arguments in [[flags.as_slice(), conflict], [conflict, flags.as_slice()]] {
                let result = Args::parse(arguments.into_iter().flatten().map(OsString::from));
                assert!(result.is_err(), "accepted {}", conflict[0]);
            }
        }
    }

    #[test]
    fn anti_aliasing_requires_a_rendered_scene() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        let capture = parse(&["--capture", "frame.png", "--aa", "msaa4x"])?.unwrap();
        assert_eq!(
            capture.graphics.anti_aliasing,
            zeph_rhi::AntiAliasing::Msaa4x
        );
        let capture = parse(&["--capture", "frame.png", "--aa", "fxaa"])?.unwrap();
        assert_eq!(capture.graphics.anti_aliasing, zeph_rhi::AntiAliasing::Fxaa);
        assert!(parse(&["--aa", "msaa8x"]).is_err());
        assert!(parse(&["--aa", "off", "--aa", "msaa4x"]).is_err());
        assert!(parse(&["--check-project", "--aa", "msaa4x"]).is_err());
        Ok(())
    }

    #[test]
    fn temporal_aa_selects_wgpu_and_rejects_incompatible_paths() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        for flags in [
            &["--aa", "taa"][..],
            &["--capture", "frame.png", "--aa", "taa"],
            &[
                "--backend",
                "wgpu",
                "--aa",
                "taa",
                "--frames",
                "8",
                "--gpu-timing",
            ],
            &[
                "--headless",
                "--scene",
                "hierarchy",
                "--frames",
                "8",
                "--gpu-timing",
                "--timings-json",
                "run.json",
                "--aa",
                "taa",
            ],
        ] {
            let args = parse(flags)?.unwrap();
            assert!(matches!(args.backend, Backend::Wgpu));
            assert_eq!(args.graphics.anti_aliasing, AntiAliasing::Taa);
        }
        for flags in [
            &["--backend", "vulkan", "--aa", "taa"][..],
            &["--aa", "taa", "--capture", "frame.png", "--gpu-timing"],
            &["--aa", "taa", "--capture-all", "frames", "--gpu-timing"],
        ] {
            assert!(parse(flags).is_err());
        }
        Ok(())
    }

    #[test]
    fn headless_benchmark_defaults_to_wgpu_and_requires_timing_output() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        let flags = [
            "--headless",
            "--scene",
            "cube",
            "--frames",
            "2",
            "--gpu-timing",
            "--timings-json",
            "run.json",
        ];
        let args = parse(&flags)?.unwrap();
        assert!(args.headless && matches!(args.backend, Backend::Wgpu));
        let vulkan = parse(&[flags.as_slice(), &["--backend", "vulkan"]].concat())?.unwrap();
        assert!(vulkan.headless && matches!(vulkan.backend, Backend::Vulkan));
        assert!(parse(&flags[..5]).is_err());
        for conflicts in [
            &["--smoke-all"][..],
            &["--list-scenes"],
            &["--paused"],
            &["--capture", "frame.png"],
        ] {
            let args = flags.iter().copied().chain(conflicts.iter().copied());
            assert!(Args::parse(args.map(OsString::from)).is_err());
        }
        Ok(())
    }

    #[test]
    fn lighting_capture_accepts_valid_options_and_bounds_exposure() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        let args = parse(&[
            "--capture",
            "hdr.png",
            "--scene",
            "hdr-lighting",
            "--gpu-timing",
            "--lighting-view",
            "shadow",
            "--environment",
            "courtyard",
            "--exposure",
            "-2.5",
        ])?
        .unwrap();
        assert!(args.graphics.gpu_timing);
        assert_eq!(args.lighting.view, Some(LightingView::Shadow));
        assert_eq!(
            args.lighting.environment,
            Some(LightingEnvironment::Courtyard)
        );
        assert_eq!(args.lighting.exposure_ev, Some(-2.5));
        assert!(parse(&["--exposure", "NaN"]).is_err());
        assert!(parse(&["--exposure", "8.5"]).is_err());
        assert!(parse(&["--check-project", "--lighting-view", "normals"]).is_err());
        assert!(parse(&["--capture-all", "out", "--gpu-timing"]).is_err());
        Ok(())
    }

    #[test]
    fn gameplay_module_requires_a_debug_feature_and_explicit_scene() {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        let flags = [
            "--scene",
            "gameplay-reload",
            "--gameplay-module",
            "module.dll",
        ];
        assert_eq!(
            parse(&flags).is_ok(),
            cfg!(all(feature = "gameplay-reload", debug_assertions))
        );
        assert!(parse(&["--gameplay-module", "module.dll"]).is_err());
        assert!(parse(&["--scene", "cube", "--gameplay-module", "module.dll"]).is_err());
        assert!(parse(&flags[..3]).is_err());
        for extra in [
            &["--list-scenes"][..],
            &["--capture-audio", "sound.wav"],
            &["--capture-all", "out"],
            &["--gameplay-module", "other.dll"],
        ] {
            assert!(parse(&[flags.as_slice(), extra].concat()).is_err());
        }
        #[cfg(all(feature = "gameplay-reload", debug_assertions))]
        {
            let args = parse(&[flags.as_slice(), &["--capture", "scene.png"]].concat())
                .unwrap()
                .unwrap();
            assert_eq!(
                args.gameplay_path("gameplay-reload"),
                Some(std::path::Path::new("module.dll"))
            );
            assert_eq!(args.gameplay_path("cube"), None);
        }
    }

    #[test]
    fn smoke_frames_default_per_scene_and_allow_an_explicit_count() -> Result<()> {
        let default = Args::parse(["--smoke-all"].into_iter().map(OsString::from))?.unwrap();
        assert_eq!(default.frames.map(NonZeroU32::get), Some(12));
        let explicit = Args::parse(
            ["--smoke-all", "--frames", "3"]
                .into_iter()
                .map(OsString::from),
        )?
        .unwrap();
        assert_eq!(explicit.frames.map(NonZeroU32::get), Some(3));
        for flags in [
            ["--smoke-all", "--check-project"],
            ["--check-project", "--validation"],
            ["--smoke-all", "--list-scenes"],
        ] {
            assert!(Args::parse(flags.into_iter().map(OsString::from)).is_err());
        }
        assert!(
            Args::parse(
                ["--smoke-all", "--timings-json", "run.json"]
                    .into_iter()
                    .map(OsString::from)
            )
            .is_err()
        );
        assert!(
            Args::parse(
                ["--check-project", "--backend", "wgpu"]
                    .into_iter()
                    .map(OsString::from)
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn headless_capture_has_separate_timing_and_backend_options() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        let args = parse(&["--capture", "hybrid.png", "--capture-tick", "45", "--ascii"])?.unwrap();
        assert!(matches!(args.capture, Some(Capture::Scene(_))));
        assert!(matches!(args.backend, Backend::Wgpu));
        assert_eq!(args.capture_tick, Some(45));
        assert_eq!(args.ascii, Some(ascii::Source::Color));
        for flags in [
            &["--backend", "vulkan", "--capture", "image.png", "--ascii"][..],
            &["--capture-all", "out", "--overview", "--backend", "vulkan"],
            &[
                "--capture",
                "image.png",
                "--gpu-timing",
                "--scene",
                "hdr-lighting",
                "--backend",
                "vulkan",
            ],
        ] {
            assert!(matches!(parse(flags)?.unwrap().backend, Backend::Vulkan));
        }
        assert!(parse(&["--capture", "image.png", "--frames", "2"]).is_err());
        assert!(parse(&["--capture-all", "out", "--scene", "cube"]).is_err());
        assert!(parse(&["--overview"]).is_err());
        assert!(parse(&["--capture", "image.png", "--overview"]).is_err());
        let overview = parse(&["--capture-all", "out", "--overview"])?.unwrap();
        assert!(overview.overview && matches!(overview.backend, Backend::Wgpu));
        Ok(())
    }

    #[test]
    fn live_ascii_selects_wgpu_and_accepts_presented_timing() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        let args = parse(&[
            "--ascii",
            "--frames",
            "8",
            "--gpu-timing",
            "--timings-json",
            "ascii.json",
        ])?
        .unwrap();
        assert!(args.ascii == Some(ascii::Source::Color) && matches!(args.backend, Backend::Wgpu));
        assert!(args.graphics.gpu_timing);
        let native = parse(&["--ascii", "--backend", "vulkan"])?.unwrap();
        assert!(
            native.ascii == Some(ascii::Source::Color) && matches!(native.backend, Backend::Vulkan)
        );
        assert!(parse(&["--ascii", "--aa", "taa"]).is_err());
        assert!(parse(&["--ascii", "--list-scenes"]).is_err());
        assert!(parse(&["--ascii", "--check-project"]).is_err());
        assert!(
            parse(&[
                "--ascii",
                "--scene",
                "hybrid",
                "--input-replay",
                "input.json"
            ])
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn depth_ascii_accepts_spatial_playback_and_image_capture() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        for args in [
            &["--ascii-depth", "--backend", "vulkan", "--aa", "msaa4x"][..],
            &["--ascii-depth", "--capture", "depth.png", "--aa", "fxaa"],
        ] {
            assert_eq!(parse(args)?.unwrap().ascii, Some(ascii::Source::Depth));
        }
        assert!(parse(&["--ascii-depth", "--capture", "depth.png", "--aa", "taa"]).is_err());
        assert!(parse(&["--ascii-depth", "--capture", "depth.png", "--gpu-timing"]).is_err());
        assert!(
            parse(&[
                "--ascii-depth",
                "--scene",
                "spatial-audio",
                "--capture-audio",
                "sound.wav"
            ])
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn audio_capture_is_separate_from_graphics_and_live_playback() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        let flags = ["--scene", "spatial-audio", "--capture-audio", "sound.WAV"];
        assert!(matches!(
            parse(&flags)?.unwrap().capture,
            Some(Capture::Audio(_))
        ));
        for extra in [
            &["--capture", "image.png"][..],
            &["--frames", "2"],
            &["--backend", "wgpu"],
            &["--capture-tick", "1"],
            &["--overview"],
            &["--validation"],
        ] {
            assert!(parse(&[flags.as_slice(), extra].concat()).is_err());
        }
        assert!(parse(&["--capture-audio", "sound.wav"]).is_err());
        assert!(parse(&["--scene", "spatial-audio", "--capture-audio", "sound.ogg"]).is_err());
        assert!(parse(&["--scene", "spatial-audio"])?.unwrap().live_audio());
        for disabled in [
            &["--mute"][..],
            &["--frames", "2"],
            &["--gpu-timing"],
            &["--smoke-all"],
        ] {
            assert!(!parse(disabled)?.unwrap().live_audio());
        }
        Ok(())
    }

    #[test]
    fn image_capture_accepts_explicit_dimensions_with_bounded_ascii_cells() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        let args = parse(&["--capture", "frame.png", "--capture-size", "1920x1080"])?.unwrap();
        assert_eq!(
            args.capture_size,
            Some(Extent {
                width: 1920,
                height: 1080
            })
        );
        assert!(parse(&["--capture-size", "1920x1080"]).is_err());
        assert!(parse(&["--capture", "frame.png", "--capture-size", "4097x1080"]).is_err());
        assert!(
            parse(&[
                "--capture",
                "frame.png",
                "--ascii",
                "--capture-size",
                "7x10"
            ])
            .is_err()
        );
        Ok(())
    }
}
