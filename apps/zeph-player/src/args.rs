use std::{ffi::OsString, num::NonZeroU32, path::PathBuf};

use anyhow::{Context, Result, bail, ensure};
use zeph_render::{
    LightingEnvironment, LightingOverrides, LightingView, Project, RigidBatching, SceneRenderer,
    project_manifest_path,
    settings::{
        FrameGeneration, FrameLimit, GraphicsPreset, RenderScale, Resolution, ResolvedSettings,
        SettingsLayers, SettingsPatch, Upscaling, VSync, WindowMode,
    },
};
use zeph_rhi::{AntiAliasing, Extent, Options, ReflexMode, ascii};

pub(super) const HELP: &str = "Zeph3D Player

  --project PATH         Project directory or manifest (default projects/showcase)
  --list-scenes          List the project's scene IDs and exit
  --check-project        Check all scenes without a window or audio device
  --animation-events TICKS  Report animation events as JSON after 0 to 36000 fixed updates (requires --scene)
  --input-replay PATH    Replay physical events or recorded action frames without a window (requires --scene)
  --record-action-replay PATH  Record interactive play or normalize a physical input trace (requires --scene)
  --ui-settings PATH    Load and save runtime UI preferences at this path
  --settings-profile PATH  Load read-only defaults below saved preferences
  --graphics-preset project|engine-defaults|highest  Override settings for this launch
  --shadows authored|off  Use authored shadows or turn them off
  --player-settings PATH  Load persisted display and graphics preferences
  --smoke-all            Present all scenes in one window (12 frames per scene by default)
  --capture FILE.png     Render one scene to PNG without opening a window
  --capture-all DIR      Render all scenes to PNGs in a new directory
  --capture-sequence DIR Render a --camera-path to numbered PNGs at 60 FPS
  --camera-path FILE     Play a JSON camera path in sequence capture or a fixed-frame run
  --capture-audio FILE.wav  Mix 3 seconds of a scene to a WAV (requires --scene)
  --overview             Include a labeled thumbnail sheet with --capture-all
  --capture-tick N       Capture after N fixed updates (0 to 3600, default 0)
  --capture-size WxH     Image capture size (default 960x600, maximum 4096 per side)
  --size WxH             Window or headless benchmark size in pixels
  --window-mode MODE     Start windowed or borderless
  --frame-limit unlimited|30|60|120|144|165|240  Cap rendered frames per second in a window
  --vsync on|off         Synchronize presentation with the display by default
  --ssao authored|off    Use the scene's ambient occlusion or disable it
  --fog authored|off     Use the scene's fog or disable it
  --bloom authored|off   Use the scene's bloom or disable it
  --foliage-density authored|full  Use tagged foliage distance limits or full density
  --ascii                Render colored ASCII glyphs in live playback or PNG captures
  --ascii-depth          Choose glyphs by camera depth, using scene color as ink
  --ascii-contour        Render colored ASCII with tinted cells and directional edge glyphs
  --debug-colliders      Start physics scenes with collider outlines
  --lighting-view MODE   lit|shadow|normals|linear|environment|local_lights|local_shadows|fog|bloom|ungraded|ao|depth|cascades
  --environment PRESET   studio|courtyard for HDR lighting
  --exposure EV          HDR exposure from -8 to 8
  --scene ID             Select a scene from the project
  --backend vulkan|wgpu  Renderer (offscreen defaults to wgpu, Windows/Linux presentation to Vulkan)
  --aa off|msaa4x|fxaa|taa  Anti-aliasing (default off, taa uses wgpu)
  --upscaling off|fsr-quality|dlss-{quality,balanced,performance}|xess-{quality,balanced,performance}
                       Use DLSS on Windows Vulkan or Direct3D 12, or FSR or XeSS on Direct3D 12
  --render-scale recommended|N  Request a DLSS or XeSS input percentage from 25 to 100
  --dlss-model auto|preset-j|preset-k|preset-m  Request a DLSS model preset
  --reflex off|on|boost   Select NVIDIA Reflex Low Latency for a Direct3D 12 window
  --frame-generation off|on  Use DLSS Frame Generation in a borderless Direct3D 12 window
  --ray-shadows          Try hybrid spot shadows in offscreen Temporal AA
  --paused               Start with animation paused
  --mute                 Disable live audio
  --frames COUNT         Render COUNT frames per scene at fixed steps and exit
  --headless             Time a fixed-step scene without a window or color readback
  --gpu-timing           Measure GPU frame passes or the passes of one HDR capture
  --stats                Show live performance statistics on startup (F3 toggles)
  --frame-log PATH       Save recent presentation intervals and input tick counts on exit (new JSON file)
  --timings-json FILE    Save per-frame samples (requires --frames and --gpu-timing)
  --warmup COUNT         Exclude the first COUNT frames from timing summaries (default 0)
  --diagnose-visibility-uploads automatic|dense  Compare wgpu offscreen candidate uploads with AA off
  --texture-rgba8        Use RGBA8 when uploading Basis textures
  --texture-mip-budget-mib MIB  Try budgeted texture mips in a window or on an offscreen camera path with AA off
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
    settings_profile: Option<PathBuf>,
    pub player_settings: Option<PathBuf>,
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
    pub visibility_upload_diagnostic: Option<bool>,
    pub stats: bool,
    pub frame_log: Option<PathBuf>,
    pub timing_output: Option<PathBuf>,
    pub warmup_frames: u32,
    pub texture_rgba8: bool,
    pub texture_mip_budget_mib: Option<u32>,
    pub lighting: LightingOverrides,
    backend_requested: bool,
    pub launch_settings: SettingsPatch,
    pub launch_preset: GraphicsPreset,
    profile_settings: SettingsPatch,
    pub user_settings: SettingsPatch,
    pub runtime_settings: Option<ResolvedSettings>,
    startup_settings: Option<ResolvedSettings>,
    #[cfg(feature = "tracy")]
    pub tracy_wait_ms: Option<u32>,
    #[cfg(all(feature = "gameplay-reload", debug_assertions))]
    gameplay_module: Option<PathBuf>,
}

impl Args {
    pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        let mut backend_requested = false;
        let mut aa_requested = false;
        let mut warmup_requested = false;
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
            settings_profile: None,
            player_settings: None,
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
            visibility_upload_diagnostic: None,
            stats: false,
            frame_log: None,
            timing_output: None,
            warmup_frames: 0,
            texture_rgba8: false,
            texture_mip_budget_mib: None,
            lighting: LightingOverrides::default(),
            backend_requested: false,
            launch_settings: SettingsPatch::default(),
            launch_preset: GraphicsPreset::default(),
            profile_settings: SettingsPatch::default(),
            user_settings: SettingsPatch::default(),
            runtime_settings: None,
            startup_settings: None,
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
                Some("--settings-profile") => {
                    ensure!(
                        options.settings_profile.is_none(),
                        "specify --settings-profile once"
                    );
                    options.settings_profile = Some(value()?.into());
                }
                Some("--player-settings") => {
                    options.player_settings = Some(PathBuf::from(value()?));
                }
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
                        options.launch_settings.resolution = Some(Resolution::new(width, height)?);
                    } else {
                        options.capture_size = size;
                    }
                }
                Some("--window-mode") => {
                    options.launch_settings.window_mode = Some(
                        value()?
                            .to_str()
                            .and_then(|mode| mode.parse().ok())
                            .context("--window-mode expects windowed or borderless")?,
                    );
                }
                Some("--frame-limit") => {
                    ensure!(
                        options.launch_settings.frame_limit.is_none(),
                        "specify --frame-limit once"
                    );
                    options.launch_settings.frame_limit = Some(
                        value()?
                            .to_str()
                            .and_then(|limit| limit.parse().ok())
                            .context(
                                "--frame-limit expects unlimited, 30, 60, 120, 144, 165 or 240",
                            )?,
                    );
                }
                Some("--vsync") => {
                    ensure!(
                        options.launch_settings.vsync.is_none(),
                        "specify --vsync once"
                    );
                    options.launch_settings.vsync = Some(
                        value()?
                            .to_str()
                            .and_then(|mode| mode.parse().ok())
                            .context("--vsync expects on or off")?,
                    );
                }
                Some("--graphics-preset") => {
                    let preset = value()?;
                    options.launch_preset = GraphicsPreset::ALL
                        .into_iter()
                        .find(|candidate| preset == candidate.as_str())
                        .context("--graphics-preset expects project, engine-defaults or highest")?;
                }
                Some(flag @ ("--ssao" | "--fog" | "--bloom" | "--shadows")) => {
                    let effect = value()?
                        .to_str()
                        .and_then(|effect| effect.parse().ok())
                        .with_context(|| format!("{flag} expects authored or off"))?;
                    match flag {
                        "--ssao" => options.launch_settings.ambient_occlusion = Some(effect),
                        "--fog" => options.launch_settings.fog = Some(effect),
                        "--shadows" => options.launch_settings.shadows = Some(effect),
                        _ => options.launch_settings.bloom = Some(effect),
                    }
                }
                Some("--foliage-density") => {
                    ensure!(
                        options.launch_settings.foliage_density.is_none(),
                        "specify --foliage-density once"
                    );
                    options.launch_settings.foliage_density = Some(
                        value()?
                            .to_str()
                            .and_then(|mode| mode.parse().ok())
                            .context("--foliage-density expects authored or full")?,
                    );
                }
                Some("--ascii") => options.ascii = Some(ascii::Source::Color),
                Some("--ascii-depth") => options.ascii = Some(ascii::Source::Depth),
                Some("--ascii-contour") => options.ascii = Some(ascii::Source::Contour),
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
                    options.launch_settings.anti_aliasing = Some(options.graphics.anti_aliasing);
                }
                Some("--upscaling") => {
                    ensure!(
                        options.launch_settings.upscaling.is_none(),
                        "specify --upscaling once"
                    );
                    options.launch_settings.upscaling = Some(
                        value()?
                            .to_str()
                            .context("--upscaling requires a UTF-8 value")?
                            .parse()
                            .map_err(anyhow::Error::msg)
                            .context("invalid --upscaling value")?,
                    );
                }
                Some("--render-scale") => {
                    ensure!(
                        options.launch_settings.render_scale.is_none(),
                        "specify --render-scale once"
                    );
                    options.launch_settings.render_scale = Some(
                        value()?
                            .to_str()
                            .context("--render-scale requires a UTF-8 value")?
                            .parse::<RenderScale>()
                            .map_err(anyhow::Error::msg)
                            .context("invalid --render-scale value")?,
                    );
                }
                Some("--dlss-model") => {
                    ensure!(
                        options.launch_settings.dlss_model.is_none(),
                        "specify --dlss-model once"
                    );
                    options.launch_settings.dlss_model = Some(
                        value()?
                            .to_str()
                            .context("--dlss-model requires a UTF-8 value")?
                            .parse()
                            .map_err(anyhow::Error::msg)
                            .context("invalid --dlss-model value")?,
                    );
                }
                Some("--reflex") => {
                    ensure!(
                        options.launch_settings.reflex.is_none(),
                        "specify --reflex once"
                    );
                    options.launch_settings.reflex = Some(
                        value()?
                            .to_str()
                            .and_then(|mode| mode.parse().ok())
                            .context("--reflex expects off, on or boost")?,
                    );
                }
                Some("--frame-generation") => {
                    ensure!(
                        options.launch_settings.frame_generation.is_none(),
                        "specify --frame-generation once"
                    );
                    options.launch_settings.frame_generation = Some(
                        value()?
                            .to_str()
                            .and_then(|mode| mode.parse().ok())
                            .context("--frame-generation expects off or on")?,
                    );
                }
                Some("--gpu-timing") => options.graphics.gpu_timing = true,
                Some("--ray-shadows") => options.ray_shadows = true,
                Some("--diagnose-visibility-uploads") => {
                    options.visibility_upload_diagnostic = Some(match value()?.to_str() {
                        Some("automatic") => false,
                        Some("dense") => true,
                        _ => bail!("--diagnose-visibility-uploads expects automatic or dense"),
                    });
                }
                Some("--stats") => options.stats = true,
                Some("--frame-log") => options.frame_log = Some(PathBuf::from(value()?)),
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
                Some("--warmup") => {
                    warmup_requested = true;
                    options.warmup_frames = value()?
                        .to_str()
                        .context("invalid --warmup value")?
                        .parse()
                        .context("--warmup expects a nonnegative integer")?;
                }
                Some("--texture-rgba8") => options.texture_rgba8 = true,
                Some("--texture-mip-budget-mib") => {
                    ensure!(
                        options.texture_mip_budget_mib.is_none(),
                        "specify --texture-mip-budget-mib once"
                    );
                    options.texture_mip_budget_mib = Some(
                        value()?
                            .to_str()
                            .context("invalid --texture-mip-budget-mib value")?
                            .parse::<NonZeroU32>()
                            .context("--texture-mip-budget-mib expects a positive integer")?
                            .get(),
                    );
                }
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
        } else if options.camera_path.is_some() && !options.headless {
            ensure!(
                options.scene.is_some()
                    && options.frames.is_some()
                    && !options.paused
                    && !options.smoke_all
                    && !options.list_scenes
                    && !options.check_project
                    && options.capture.is_none()
                    && options.input_replay.is_none()
                    && options.record_action_replay.is_none(),
                "windowed --camera-path requires --scene and matching --frames on a running single scene"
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
        if matches!(
            options.ascii,
            Some(ascii::Source::Depth | ascii::Source::Contour)
        ) && options.capture.is_some()
        {
            ensure!(
                options.graphics.anti_aliasing != AntiAliasing::Taa && !options.graphics.gpu_timing,
                "Depth and contour ASCII captures use spatial anti-aliasing without per-pass GPU timings"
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
        if warmup_requested {
            ensure!(
                options.timing_output.is_some()
                    && options
                        .frames
                        .is_some_and(|count| options.warmup_frames < count.get()),
                "--warmup requires --timings-json and must be less than --frames"
            );
        }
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
        if options.visibility_upload_diagnostic.is_some() {
            ensure!(
                matches!(options.backend, Backend::Wgpu)
                    && options.graphics.anti_aliasing == AntiAliasing::Off
                    && options.ascii.is_none()
                    && (options.headless || matches!(options.capture, Some(Capture::Scene(_)))),
                "visibility upload diagnostics require --backend wgpu, AA off and an offscreen scene"
            );
        }
        let render = !options.list_scenes
            && !options.check_project
            && options.capture.is_none()
            && options.animation_events.is_none()
            && options.input_replay.is_none();
        if options.texture_mip_budget_mib.is_some() {
            let presented = render && !options.headless && options.ascii.is_none();
            let offscreen =
                options.headless || matches!(options.capture, Some(Capture::Sequence(_)));
            ensure!(
                options.graphics.anti_aliasing == AntiAliasing::Off
                    && (presented || (offscreen && options.camera_path.is_some())),
                "--texture-mip-budget-mib requires AA off and either a player window or an offscreen camera path"
            );
        }
        ensure!(
            options.launch_preset == GraphicsPreset::Project || render,
            "--graphics-preset requires a running scene"
        );
        ensure!(
            !options.stats || (render && !options.headless),
            "--stats requires a player window"
        );
        if let Some(path) = &options.frame_log {
            ensure!(
                render && !options.headless && !options.smoke_all,
                "--frame-log requires a single player window"
            );
            ensure!(
                !path.exists()
                    && path
                        .parent()
                        .is_some_and(|p| p.as_os_str().is_empty() || p.is_dir()),
                "--frame-log needs a new file in an existing directory"
            );
        }
        ensure!(
            options.render_size.is_none() || render,
            "--size requires a player window or headless benchmark"
        );
        ensure!(
            options.launch_settings.window_mode.is_none() || (render && !options.headless),
            "--window-mode requires a player window"
        );
        ensure!(
            (options.launch_settings.frame_limit.is_none()
                && options.launch_settings.vsync.is_none())
                || (render && !options.headless),
            "--frame-limit and --vsync require a player window"
        );
        ensure!(
            options.launch_settings.upscaling.unwrap_or_default() == Upscaling::Off
                || (render && !options.headless && options.ascii.is_none()),
            "--upscaling requires a non-ASCII player window"
        );
        ensure!(
            (options.launch_settings.render_scale.is_none()
                && options.launch_settings.dlss_model.is_none())
                || (render && !options.headless && options.ascii.is_none()),
            "--render-scale and --dlss-model require a non-ASCII player window"
        );
        ensure!(
            options.reflex() == ReflexMode::Off
                || (render && !options.headless && options.ascii.is_none()),
            "--reflex on or boost requires a non-ASCII player window"
        );
        ensure!(
            options.frame_generation() == FrameGeneration::Off
                || (render && !options.headless && options.ascii.is_none()),
            "--frame-generation on requires a non-ASCII player window"
        );
        ensure!(
            options.launch_settings.foliage_density.is_none()
                || render
                || options.capture.is_some(),
            "--foliage-density requires a rendered scene"
        );
        ensure!(
            !(options.list_scenes || options.check_project || options.animation_events.is_some())
                || (options.launch_settings.ambient_occlusion.is_none()
                    && options.launch_settings.fog.is_none()
                    && options.launch_settings.bloom.is_none()
                    && options.launch_settings.shadows.is_none()),
            "--ssao, --fog, --bloom and --shadows require a rendered scene"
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
        options.backend_requested = backend_requested;
        options.project = project_manifest_path(&options.project);
        Ok(Some(options))
    }

    pub fn resolve_settings(&mut self, project: &Project) -> Result<()> {
        if self.player_settings.is_none()
            && self.interactive_settings()
            && project
                .scenes
                .iter()
                .any(|scene| scene.player_settings_labels().is_some())
        {
            self.player_settings = crate::preferences::project_path(&self.project, project);
        }
        if let Some(path) = self.settings_profile.as_deref() {
            self.profile_settings =
                crate::preferences::load_profile(path, self.player_settings.as_deref())?;
        }
        if let Some(path) = self.player_settings.as_deref() {
            self.user_settings = crate::preferences::load(path)?;
        }
        let settings = self.settings_for_user(project, &self.user_settings);
        if self.capture.is_none() && self.input_replay.is_none() {
            self.graphics.anti_aliasing = settings.anti_aliasing.value;
            ensure!(
                self.texture_mip_budget_mib.is_none()
                    || (self.graphics.anti_aliasing == AntiAliasing::Off
                        && (self.headless || settings.upscaling.value == Upscaling::Off)),
                "--texture-mip-budget-mib requires AA off and no window upscaling after resolving graphics settings"
            );
            self.render_size = settings.resolution.value.map(Resolution::extent);
            if self.graphics.anti_aliasing == AntiAliasing::Taa {
                ensure!(
                    !self.backend_requested || matches!(self.backend, Backend::Wgpu),
                    "the selected anti-aliasing setting requires --backend wgpu"
                );
                ensure!(
                    self.ascii.is_none(),
                    "Temporal AA is unavailable in ASCII mode"
                );
                self.backend = Backend::Wgpu;
            }
            if (settings.upscaling.value != Upscaling::Off
                || settings.reflex.value != ReflexMode::Off
                || project.nvidia().is_some())
                && !self.backend_requested
                && self.can_request_upscaling()
            {
                self.backend = Backend::Wgpu;
            }
        }
        self.runtime_settings = Some(settings);
        self.startup_settings = Some(settings);
        Ok(())
    }

    pub fn startup_settings(&self) -> Option<ResolvedSettings> {
        self.startup_settings
    }

    pub fn settings_for_user(&self, project: &Project, user: &SettingsPatch) -> ResolvedSettings {
        if self.launch_preset == GraphicsPreset::EngineDefaults {
            return SettingsLayers {
                launch: Some(&self.launch_settings),
                ..SettingsLayers::default()
            }
            .effective();
        }
        let highest = SettingsPatch::default().highest_graphics();
        SettingsLayers {
            project: Some(project.default_settings()),
            profile: Some(&self.profile_settings),
            launch: Some(&self.launch_settings),
            user: Some(user),
            session: (self.launch_preset == GraphicsPreset::Highest).then_some(&highest),
            ..SettingsLayers::default()
        }
        .effective()
    }

    pub fn interactive_settings(&self) -> bool {
        self.frames.is_none()
            && !self.headless
            && self.capture.is_none()
            && self.input_replay.is_none()
            && self.record_action_replay.is_none()
    }

    pub fn has_settings_profile(&self) -> bool {
        self.settings_profile.is_some()
    }

    #[cfg(windows)]
    pub fn can_fallback_to_direct3d12(&self) -> bool {
        matches!(self.backend, Backend::Vulkan)
            && !self.backend_requested
            && zeph_rhi_wgpu::direct3d12_backend_allowed()
    }

    pub fn can_request_taa(&self) -> bool {
        self.ascii.is_none() && (!self.backend_requested || matches!(self.backend, Backend::Wgpu))
    }

    pub fn can_request_upscaling(&self) -> bool {
        cfg!(windows) && !self.headless && self.can_request_taa()
    }

    pub fn uses_vulkan_upscaling(&self) -> bool {
        cfg!(windows)
            && !self.headless
            && self.ascii.is_none()
            && (matches!(self.backend, Backend::Vulkan) && self.backend_requested
                || !zeph_rhi_wgpu::direct3d12_backend_allowed()
                    && zeph_rhi_wgpu::vulkan_backend_allowed())
    }

    pub fn upscaling(&self) -> Upscaling {
        self.startup_settings
            .map(|settings| settings.upscaling.value)
            .or(self.launch_settings.upscaling)
            .unwrap_or_default()
    }

    #[cfg(any(windows, test))]
    pub fn render_scale(&self) -> RenderScale {
        self.startup_settings
            .map(|settings| settings.render_scale.value)
            .or(self.launch_settings.render_scale)
            .unwrap_or_default()
    }

    pub fn reflex(&self) -> ReflexMode {
        self.startup_settings
            .map(|settings| settings.reflex.value)
            .or(self.launch_settings.reflex)
            .unwrap_or_default()
    }

    pub fn frame_generation(&self) -> FrameGeneration {
        self.startup_settings
            .map(|settings| settings.frame_generation.value)
            .or(self.launch_settings.frame_generation)
            .unwrap_or_default()
    }

    pub fn window_mode(&self) -> WindowMode {
        self.runtime_settings
            .map(|settings| settings.window_mode.value)
            .unwrap_or_default()
    }

    pub fn frame_limit(&self) -> FrameLimit {
        self.runtime_settings
            .map(|settings| settings.frame_limit.value)
            .unwrap_or_default()
    }

    pub fn vsync(&self) -> VSync {
        self.runtime_settings
            .map(|settings| settings.vsync.value)
            .unwrap_or_default()
    }

    pub fn live_audio(&self) -> bool {
        !self.mute && self.frames.is_none() && !self.graphics.gpu_timing
    }

    fn rigid_batching(&self, requested: Option<&str>) -> RigidBatching {
        // Ray acceleration structures require static, scalar instance transforms.
        match (self.ray_shadows, requested) {
            (false, Some("1")) => RigidBatching::Adjacent,
            (false, Some("reorder")) => RigidBatching::Reorder,
            _ => RigidBatching::Disabled,
        }
    }

    pub fn make_scene(&self, project: &Project, index: usize) -> Result<SceneRenderer> {
        let batching = self.rigid_batching(std::env::var("ZEPH_RIGID_BATCHING").ok().as_deref());
        let mut scene = SceneRenderer::with_rigid_batching(project, index, batching)?;
        if let Some(settings) = self.runtime_settings {
            scene.apply_runtime_effects(settings);
        }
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
    {
        let package = directory.join("project.json");
        if package.is_file() {
            return package;
        }
    }
    PathBuf::from("projects/showcase")
}

#[cfg(test)]
mod tests;
