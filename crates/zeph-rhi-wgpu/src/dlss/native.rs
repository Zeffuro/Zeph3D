use std::{
    ffi::{CStr, c_void},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr::{NonNull, null_mut},
};

use anyhow::{Context, Result, ensure};
use zeph_rhi::{Extent, LatencyInput, ReflexMode, ReflexReport};

use super::{Camera, DlssSettings};

unsafe extern "system" {
    fn LoadLibraryExW(path: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

const LOAD_DIRECTORY_AND_SYSTEM32: u32 = 0x900;

pub(crate) struct Library(NonNull<c_void>);

impl Library {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let wide = wide(path);
        let module =
            unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_DIRECTORY_AND_SYSTEM32) };
        NonNull::new(module).map(Self).with_context(|| {
            format!(
                "loading {} failed: {}",
                path.display(),
                std::io::Error::last_os_error()
            )
        })
    }

    pub(crate) fn address(&self, name: &CStr) -> Result<*mut c_void> {
        let address = unsafe { GetProcAddress(self.0.as_ptr(), name.as_ptr().cast()) };
        ensure!(
            !address.is_null(),
            "missing Streamline bridge export {name:?}"
        );
        Ok(address)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0.as_ptr()) };
    }
}

pub(crate) fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub(super) fn dos_path(path: &Path) -> Result<PathBuf> {
    let path = path
        .to_str()
        .context("Streamline directory is not Unicode")?;
    Ok(path
        .strip_prefix(r"\\?\UNC\")
        .map(|path| PathBuf::from(format!(r"\\{path}")))
        .unwrap_or_else(|| PathBuf::from(path.strip_prefix(r"\\?\").unwrap_or(path))))
}

type Version = unsafe extern "C" fn() -> u32;
type Configure = unsafe extern "C" fn(*mut c_void, u32, u32, u32) -> bool;
type Open = unsafe extern "C" fn(*const u16, *const u8, *const u8, u32, bool) -> *mut c_void;
type Attach = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    bool,
    u32,
    u32,
    u32,
    &mut u32,
    &mut u32,
) -> bool;
type Resize = unsafe extern "C" fn(*mut c_void, u32, u32, &mut u32, &mut u32) -> bool;
type Evaluate = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    *mut c_void,
    &Camera,
    *mut c_void,
) -> bool;
type Present = unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32;
type PresentWithGeneration = unsafe extern "C" fn(*mut c_void, *mut c_void, bool) -> i32;
type GeneratedFrames = unsafe extern "C" fn(*mut c_void) -> u64;
type Close = unsafe extern "C" fn(*mut c_void);
type ReflexValue = unsafe extern "C" fn(*mut c_void) -> u32;
type BeginFrame = unsafe extern "C" fn(*mut c_void, bool, bool) -> bool;
type BeginRender = unsafe extern "C" fn(*mut c_void) -> bool;
type Report = unsafe extern "C" fn(*mut c_void, &mut u32, &mut u64) -> bool;

pub(super) struct Configuration {
    configure: Configure,
    settings: DlssSettings,
}

impl Configuration {
    pub(super) fn load(
        library: &Library,
        export: &CStr,
        settings: DlssSettings,
    ) -> Result<Option<Self>> {
        if settings == DlssSettings::default() {
            return Ok(None);
        }
        ensure!(
            settings
                .requested_percent
                .is_none_or(|percent| (1..=100).contains(&percent)),
            "DLSS render scale must be between 1% and 100%"
        );
        let address = library.address(export).context(
            "update the Streamline runtime to use DLSS quality, model, or render scale overrides",
        )?;
        let configure = unsafe { std::mem::transmute::<*mut c_void, Configure>(address) };
        Ok(Some(Self {
            configure,
            settings,
        }))
    }

    pub(super) unsafe fn apply(self, session: NonNull<c_void>) -> Result<()> {
        ensure!(
            unsafe {
                (self.configure)(
                    session.as_ptr(),
                    self.settings.mode as u32,
                    self.settings.model as u32,
                    u32::from(self.settings.requested_percent.unwrap_or(0)),
                )
            },
            "Streamline bridge rejected DLSS settings"
        );
        Ok(())
    }
}

struct Generation {
    present: PresentWithGeneration,
    frames: GeneratedFrames,
}

pub(super) struct Native {
    session: NonNull<c_void>,
    attach: Attach,
    resize: Resize,
    evaluate: Evaluate,
    present: Present,
    generation: Option<Generation>,
    close: Close,
    mode: ReflexValue,
    message: ReflexValue,
    begin_frame: BeginFrame,
    begin_render: BeginRender,
    report: Report,
    _library: Library,
}

impl Native {
    pub(super) fn open(
        settings: Option<DlssSettings>,
        frame_generation: bool,
        identity: zeph_streamline::Identity,
    ) -> Result<Self> {
        let dlss = settings.is_some();
        let runtime = zeph_streamline::runtime_dir()?;
        zeph_streamline::verify_payload(&runtime, dlss, frame_generation)?;
        let sdk = runtime
            .join("sl.interposer.dll")
            .canonicalize()
            .with_context(|| format!("Streamline runtime missing from {}", runtime.display()))?;
        // The SDK expects an ordinary DOS path when validating its plugins.
        let directory = dos_path(sdk.parent().context("missing Streamline directory")?)?;
        let library = Library::open(&runtime.join(zeph_streamline::BRIDGE_NAME))?;
        macro_rules! function {
            ($name:expr, $signature:ty) => {{
                let address = library.address($name)?;
                unsafe { std::mem::transmute::<*mut c_void, $signature>(address) }
            }};
        }
        let version = function!(c"zeph_streamline_abi_v3", Version);
        ensure!(
            unsafe { version() } == zeph_streamline::BRIDGE_ABI,
            "unsupported Streamline bridge ABI"
        );
        let (open, generation) = if frame_generation {
            (
                function!(c"zeph_frame_generation_open", Open),
                Some(Generation {
                    present: function!(c"zeph_frame_generation_present", PresentWithGeneration),
                    frames: function!(c"zeph_frame_generation_report", GeneratedFrames),
                }),
            )
        } else {
            (function!(c"zeph_dlss_open", Open), None)
        };
        let attach = function!(c"zeph_dlss_attach", Attach);
        let resize = function!(c"zeph_dlss_resize", Resize);
        let evaluate = function!(c"zeph_dlss_evaluate", Evaluate);
        let present = function!(c"zeph_dlss_present", Present);
        let close = function!(c"zeph_dlss_close", Close);
        let mode = function!(c"zeph_reflex_mode", ReflexValue);
        let message = function!(c"zeph_reflex_message", ReflexValue);
        let begin_frame = function!(c"zeph_reflex_begin_frame", BeginFrame);
        let begin_render = function!(c"zeph_reflex_begin_render", BeginRender);
        let report = function!(c"zeph_reflex_report", Report);
        let configuration = Configuration::load(
            &library,
            c"zeph_dlss_configure_v1",
            settings.unwrap_or_default(),
        )?;
        let path = wide(&directory);
        let version = concat!("Zeph3D ", env!("CARGO_PKG_VERSION"), "\0");
        let project_id = identity.project_id.map(|uuid| {
            let mut buffer = [0; 37];
            uuid.hyphenated().encode_lower(&mut buffer[..36]);
            buffer
        });
        let project_id = project_id
            .as_ref()
            .map_or(std::ptr::null(), |uuid| uuid.as_ptr());
        let application_id = identity.application_id.unwrap_or(0);
        let session = NonNull::new(unsafe {
            open(
                path.as_ptr(),
                version.as_ptr(),
                project_id,
                application_id,
                dlss,
            )
        })
        .context("initialize the signed Streamline runtime")?;
        let native = Self {
            session,
            attach,
            resize,
            evaluate,
            present,
            generation,
            close,
            mode,
            message,
            begin_frame,
            begin_render,
            report,
            _library: library,
        };
        if let Some(configuration) = configuration {
            unsafe { configuration.apply(session) }?;
        }
        Ok(native)
    }

    pub(super) unsafe fn attach(
        &mut self,
        device: *mut c_void,
        queue: *mut c_void,
        window: *mut c_void,
        bgra: bool,
        output: Extent,
        reflex: ReflexMode,
    ) -> Result<Extent> {
        let mut input = Extent {
            width: 0,
            height: 0,
        };
        ensure!(
            unsafe {
                (self.attach)(
                    self.session.as_ptr(),
                    device,
                    queue,
                    window,
                    bgra,
                    output.width,
                    output.height,
                    reflex as u32,
                    &mut input.width,
                    &mut input.height,
                )
            },
            "Streamline is unavailable for this Direct3D 12 adapter or window"
        );
        Ok(input)
    }

    pub(super) fn resize(&mut self, output: Extent) -> Result<Extent> {
        let mut input = Extent {
            width: 0,
            height: 0,
        };
        ensure!(
            unsafe {
                (self.resize)(
                    self.session.as_ptr(),
                    output.width,
                    output.height,
                    &mut input.width,
                    &mut input.height,
                )
            },
            "resize the Streamline swapchain and DLSS viewport"
        );
        Ok(input)
    }

    pub(super) unsafe fn evaluate(
        &mut self,
        [color, depth, motion, output, exposure]: [*mut c_void; 5],
        camera: &Camera,
    ) -> Result<()> {
        ensure!(
            unsafe {
                (self.evaluate)(
                    self.session.as_ptr(),
                    color,
                    depth,
                    motion,
                    output,
                    camera,
                    exposure,
                )
            },
            "evaluate DLSS frame"
        );
        Ok(())
    }

    pub(super) unsafe fn present(&mut self, color: *mut c_void, hudless: bool) -> Result<bool> {
        let status = unsafe {
            match &self.generation {
                Some(generation) => (generation.present)(self.session.as_ptr(), color, hudless),
                None => (self.present)(self.session.as_ptr(), color),
            }
        };
        match status {
            1 => Ok(true),
            0 => Ok(false),
            _ => anyhow::bail!("present the Streamline swapchain"),
        }
    }

    pub(super) fn generated_frames(&self) -> Option<u64> {
        self.generation
            .as_ref()
            .map(|generation| unsafe { (generation.frames)(self.session.as_ptr()) })
    }

    pub(super) fn reflex_mode(&self) -> ReflexMode {
        match unsafe { (self.mode)(self.session.as_ptr()) } {
            1 => ReflexMode::On,
            2 => ReflexMode::Boost,
            _ => ReflexMode::Off,
        }
    }

    pub(super) fn latency_message(&self) -> Option<u32> {
        let message = unsafe { (self.message)(self.session.as_ptr()) };
        (message != 0).then_some(message)
    }

    pub(super) fn begin_frame(&self, input: LatencyInput) -> Result<()> {
        ensure!(
            unsafe { (self.begin_frame)(self.session.as_ptr(), input.ping, input.flash) },
            "start the Streamline frame"
        );
        Ok(())
    }

    pub(super) fn begin_render(&self) -> Result<()> {
        ensure!(
            unsafe { (self.begin_render)(self.session.as_ptr()) },
            "mark Streamline render start"
        );
        Ok(())
    }

    pub(super) fn reflex_report(&self) -> Option<ReflexReport> {
        let mut report = ReflexReport {
            completed_frames: 0,
            latest_frame: 0,
        };
        unsafe {
            (self.report)(
                self.session.as_ptr(),
                &mut report.completed_frames,
                &mut report.latest_frame,
            )
        }
        .then_some(report)
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        unsafe { (self.close)(self.session.as_ptr()) };
    }
}
