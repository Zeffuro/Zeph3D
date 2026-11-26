use std::ffi::OsString;
use std::num::NonZeroU32;
use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

pub(crate) const HELP: &str = "Zeph3D Scene Benchmark

  zeph-bench scene --player PATH --project DIR --scene ID --backend vulkan|wgpu --output FILE
  zeph-bench compare --baseline FILE --candidate FILE
  zeph-bench buffers --backend vulkan|wgpu --output FILE (with the buffer-bench feature)
  zeph-bench textures --backend vulkan|wgpu --output FILE (with the texture-bench feature)
  zeph-bench render --backend vulkan|wgpu --output FILE (with the render-bench feature)

  --player PATH          Absolute path to a built zeph-player executable
  --project PATH         Project manifest or directory containing project.json
  --scene ID             Project scene ID
  --backend vulkan|wgpu  Renderer to measure
  --headless             Measure offscreen frames without a window or color readback
  --window-mode MODE     Override project window mode with windowed or borderless
  --aa off|msaa4x|fxaa|taa   Anti-aliasing (default off, taa requires wgpu)
  --size WxH             Render dimensions, from 1 to 4096 per side
  --camera-path PATH     Replay a fixed camera route
  --ssao authored|off    Override ambient occlusion
  --fog authored|off     Override fog
  --bloom authored|off   Override bloom
  --warmup COUNT         Frames to discard (default 30)
  --frames COUNT         Frames to measure (default 120)
  --output FILE          New JSON receipt file
  --baseline FILE        Reference benchmark receipt
  --candidate FILE       Benchmark receipt to compare
  --help                 Show this help

Buffers options
  --bytes SIZE           Bytes per upload (default 1048576)
  --warmup COUNT         Uploads to discard (default 30)
  --samples COUNT        Uploads to measure (default 120)
  --validation           Enable API validation during the buffer check

Textures options
  --width N --height N   Base extent (default 257x129)
  --textures N          Images per sample, 1 to 16 (default 16)
  --strategy batch|single  Complete all images together or wait after each (default batch)
  --warmup COUNT         Upload sets to discard (default 30)
  --samples COUNT        Upload sets to measure (default 120)
  --validation           Enable API validation during the texture check

Render options
  --draws COUNT          Draws and uniform bindings per sample, 1 to 100000 (default 1000)
  --warmup COUNT         Samples to discard (default 12)
  --samples COUNT        Samples to measure (default 40)
  --validation           Enable API validation

Compare flags increases of at least 5% and exits with code 2 at 8% or more.
Invalid or incompatible receipts exit with code 1.";

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Backend {
    Vulkan,
    Wgpu,
}

impl Backend {
    pub(crate) fn parse(value: &OsString) -> Result<Self> {
        match value.to_str() {
            Some("vulkan") => Ok(Self::Vulkan),
            Some("wgpu") => Ok(Self::Wgpu),
            _ => bail!("--backend expects vulkan or wgpu"),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Vulkan => "vulkan",
            Self::Wgpu => "wgpu",
        }
    }
}

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    #[default]
    Presented,
    Headless,
}

impl Mode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Presented => "presented",
            Self::Headless => "headless",
        }
    }
}

pub(crate) enum Action {
    Scene(Config),
    #[cfg(feature = "buffer-bench")]
    Buffers(crate::buffers::Config),
    #[cfg(feature = "texture-bench")]
    Textures(crate::textures::Config),
    #[cfg(feature = "render-bench")]
    Render(crate::render::Config),
    Compare {
        baseline: PathBuf,
        candidate: PathBuf,
    },
}

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AntiAliasing {
    #[default]
    Off,
    #[serde(rename = "msaa4x")]
    Msaa4x,
    Fxaa,
    Taa,
}

impl AntiAliasing {
    fn parse(value: &OsString) -> Result<Self> {
        match value.to_str() {
            Some("off") => Ok(Self::Off),
            Some("msaa4x") => Ok(Self::Msaa4x),
            Some("fxaa") => Ok(Self::Fxaa),
            Some("taa") => Ok(Self::Taa),
            _ => bail!("--aa expects off, msaa4x, fxaa or taa"),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Msaa4x => "msaa4x",
            Self::Fxaa => "fxaa",
            Self::Taa => "taa",
        }
    }
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WindowMode {
    Windowed,
    Borderless,
}

impl WindowMode {
    fn parse(value: &OsString) -> Result<Self> {
        match value.to_str() {
            Some("windowed") => Ok(Self::Windowed),
            Some("borderless") => Ok(Self::Borderless),
            _ => bail!("--window-mode expects windowed or borderless"),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Windowed => "windowed",
            Self::Borderless => "borderless",
        }
    }
}

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Effects {
    #[serde(skip_serializing_if = "Option::is_none")]
    ssao: Option<Effect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fog: Option<Effect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bloom: Option<Effect>,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Effect {
    Authored,
    Off,
}

impl Effects {
    pub(crate) fn arguments(self) -> impl Iterator<Item = [&'static str; 2]> {
        [
            ("--ssao", self.ssao),
            ("--fog", self.fog),
            ("--bloom", self.bloom),
        ]
        .into_iter()
        .filter_map(|(flag, value)| {
            Some([
                flag,
                match value? {
                    Effect::Authored => "authored",
                    Effect::Off => "off",
                },
            ])
        })
    }
}

impl Action {
    pub(crate) fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        match args
            .next()
            .as_deref()
            .and_then(|argument| argument.to_str())
        {
            None | Some("--help" | "-h") => Ok(None),
            Some("scene") => Ok(Config::parse(args)?.map(Self::Scene)),
            Some("compare") => Self::parse_comparison(args),
            #[cfg(feature = "buffer-bench")]
            Some("buffers") => Ok(crate::buffers::Config::parse(args)?.map(Self::Buffers)),
            #[cfg(not(feature = "buffer-bench"))]
            Some("buffers") => bail!("the buffers command requires the buffer-bench feature"),
            #[cfg(feature = "texture-bench")]
            Some("textures") => Ok(crate::textures::Config::parse(args)?.map(Self::Textures)),
            #[cfg(not(feature = "texture-bench"))]
            Some("textures") => bail!("the textures command requires the texture-bench feature"),
            #[cfg(feature = "render-bench")]
            Some("render") => Ok(crate::render::Config::parse(args)?.map(Self::Render)),
            #[cfg(not(feature = "render-bench"))]
            Some("render") => bail!("the render command requires the render-bench feature"),
            _ => bail!("expected scene, buffers, textures, render or compare. See --help."),
        }
    }

    fn parse_comparison(mut args: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        let mut baseline = None;
        let mut candidate = None;
        while let Some(flag) = args.next() {
            let slot = match flag.to_str() {
                Some("--baseline") => &mut baseline,
                Some("--candidate") => &mut candidate,
                Some("--help" | "-h") => return Ok(None),
                _ => bail!("unknown argument {flag:?}. See --help."),
            };
            ensure!(slot.is_none(), "duplicate argument {flag:?}");
            *slot = Some(
                args.next()
                    .with_context(|| format!("missing value for {flag:?}"))?
                    .into(),
            );
        }
        Ok(Some(Self::Compare {
            baseline: baseline.context("--baseline is required")?,
            candidate: candidate.context("--candidate is required")?,
        }))
    }
}

pub(crate) struct Config {
    pub(crate) player: PathBuf,
    pub(crate) project: PathBuf,
    pub(crate) output: PathBuf,
    pub(crate) scene: String,
    pub(crate) backend: Backend,
    pub(crate) mode: Mode,
    pub(crate) window_mode: Option<WindowMode>,
    pub(crate) anti_aliasing: AntiAliasing,
    pub(crate) effects: Effects,
    pub(crate) size: Option<(u32, u32)>,
    pub(crate) camera_path: Option<PathBuf>,
    pub(crate) warmup_frames: u32,
    pub(crate) sample_frames: NonZeroU32,
    pub(crate) total_frames: u32,
}

impl Config {
    fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Option<Self>> {
        let mut player: Option<PathBuf> = None;
        let mut project = None;
        let mut output = None;
        let mut scene = None;
        let mut backend = None;
        let mut mode = Mode::Presented;
        let mut window_mode = None;
        let mut anti_aliasing = None;
        let mut effects = Effects::default();
        let mut size = None;
        let mut camera_path = None;
        let mut warmup_frames = 30_u32;
        let mut sample_frames = NonZeroU32::new(120).unwrap();
        while let Some(flag) = args.next() {
            let mut value = || {
                args.next()
                    .with_context(|| format!("missing value for {flag:?}"))
            };
            match flag.to_str() {
                Some("--player") => player = Some(value()?.into()),
                Some("--project") => project = Some(value()?.into()),
                Some("--output") => output = Some(value()?.into()),
                Some("--scene") => {
                    let id = value()?
                        .into_string()
                        .ok()
                        .context("scene ID must be UTF-8")?;
                    ensure!(!id.is_empty(), "scene ID must be nonempty");
                    scene = Some(id);
                }
                Some("--backend") => backend = Some(Backend::parse(&value()?)?),
                Some("--headless") => mode = Mode::Headless,
                Some("--window-mode") => {
                    ensure!(window_mode.is_none(), "duplicate --window-mode");
                    window_mode = Some(WindowMode::parse(&value()?)?);
                }
                Some("--camera-path") => {
                    ensure!(camera_path.is_none(), "duplicate --camera-path");
                    camera_path = Some(value()?.into());
                }
                Some("--size") => {
                    ensure!(size.is_none(), "duplicate --size");
                    let input = value()?;
                    let dimension =
                        |value: &str| value.parse::<u32>().ok().filter(|v| (1..=4096).contains(v));
                    size = Some(
                        input
                            .to_str()
                            .and_then(|value| value.split_once('x'))
                            .and_then(|(w, h)| Some((dimension(w)?, dimension(h)?)))
                            .context("--size expects WxH with dimensions from 1 to 4096")?,
                    );
                }
                Some("--aa") => {
                    ensure!(anti_aliasing.is_none(), "duplicate --aa");
                    anti_aliasing = Some(AntiAliasing::parse(&value()?)?);
                }
                Some(flag @ ("--ssao" | "--fog" | "--bloom")) => {
                    let target = match flag {
                        "--ssao" => &mut effects.ssao,
                        "--fog" => &mut effects.fog,
                        _ => &mut effects.bloom,
                    };
                    ensure!(target.is_none(), "duplicate {flag}");
                    *target = Some(match value()?.to_str() {
                        Some("authored") => Effect::Authored,
                        Some("off") => Effect::Off,
                        _ => bail!("{flag} expects authored or off"),
                    });
                }
                Some("--warmup") => {
                    warmup_frames = value()?
                        .to_str()
                        .and_then(|value| value.parse().ok())
                        .context("--warmup expects a nonnegative frame count")?;
                }
                Some("--frames") => {
                    sample_frames = value()?
                        .to_str()
                        .and_then(|value| value.parse().ok())
                        .context("--frames expects a positive frame count")?;
                }
                Some("--help" | "-h") => return Ok(None),
                _ => bail!("unknown argument {flag:?}. See --help."),
            }
        }

        let player = player.context("--player is required")?;
        ensure!(player.is_absolute(), "--player must be an absolute path");
        let backend = backend.context("--backend is required")?;
        ensure!(
            mode != Mode::Headless || window_mode.is_none(),
            "--window-mode requires a presented benchmark"
        );
        let anti_aliasing = anti_aliasing.unwrap_or_default();
        ensure!(
            anti_aliasing != AntiAliasing::Taa || backend == Backend::Wgpu,
            "--aa taa requires --backend wgpu"
        );
        let total_frames = warmup_frames
            .checked_add(sample_frames.get())
            .context("warmup and measured frame counts exceed the player limit")?;
        Ok(Some(Self {
            player,
            project: project.context("--project is required")?,
            output: output.context("--output is required")?,
            scene: scene.context("--scene is required")?,
            backend,
            mode,
            window_mode,
            anti_aliasing,
            effects,
            size,
            camera_path,
            warmup_frames,
            sample_frames,
            total_frames,
        }))
    }
}
