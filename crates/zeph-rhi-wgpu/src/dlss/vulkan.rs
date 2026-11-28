use std::{
    ffi::{CStr, c_void},
    path::PathBuf,
    ptr::{NonNull, null},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use ash::vk::{self, Handle};
use wgpu::hal::{api::Vulkan, vulkan::Instance as HalInstance};
use zeph_rhi::Extent;

use crate::render::RenderDevice;

use super::{
    Buffers, Camera, Dlss, DlssSettings, Inputs, drain,
    native::{Configuration, Library, wide},
};

type Open = unsafe extern "C" fn(*const u16, *const u8, *const u8, u32) -> *mut c_void;
type Proc = unsafe extern "C" fn(*mut c_void) -> Option<vk::PFN_vkGetInstanceProcAddr>;
type Supported = unsafe extern "C" fn(*mut c_void, *mut c_void) -> bool;
type Resize = unsafe extern "C" fn(*mut c_void, u32, u32, &mut u32, &mut u32) -> bool;
type Evaluate = unsafe extern "C" fn(*mut c_void, *mut c_void, *const Image, &Camera) -> bool;
type Close = unsafe extern "C" fn(*mut c_void);

struct Lease {
    session: NonNull<c_void>,
    close: Close,
    _library: Library,
}

// Only the last owner closes the session; the HAL callback holds ownership without using it.
unsafe impl Send for Lease {}
unsafe impl Sync for Lease {}

impl Drop for Lease {
    fn drop(&mut self) {
        unsafe { (self.close)(self.session.as_ptr()) };
    }
}

pub(crate) struct Native {
    lease: Arc<Lease>,
    proc: Proc,
    supported: Supported,
    resize: Resize,
    evaluate: Evaluate,
    shutdown: Close,
    interposer: PathBuf,
    settings: DlssSettings,
}

impl Native {
    pub(crate) fn open(
        identity: zeph_streamline::Identity,
        settings: DlssSettings,
    ) -> Result<Self> {
        let runtime = zeph_streamline::runtime_dir()?;
        zeph_streamline::verify_payload(&runtime, true, false)?;
        let interposer = runtime.join("sl.interposer.dll").canonicalize()?;
        let directory = interposer
            .parent()
            .context("missing Streamline directory")?;
        let path = wide(&super::native::dos_path(directory)?);
        let library = Library::open(&runtime.join(zeph_streamline::BRIDGE_NAME))?;
        macro_rules! function {
            ($name:expr, $signature:ty) => {{
                let address = library
                    .address($name)
                    .context("update the Streamline runtime for Vulkan DLSS")?;
                unsafe { std::mem::transmute::<*mut c_void, $signature>(address) }
            }};
        }
        let open = function!(c"zeph_dlss_vk_open", Open);
        let proc = function!(c"zeph_dlss_vk_proc", Proc);
        let supported = function!(c"zeph_dlss_vk_supported", Supported);
        let resize = function!(c"zeph_dlss_vk_resize", Resize);
        let evaluate = function!(c"zeph_dlss_vk_evaluate", Evaluate);
        let shutdown = function!(c"zeph_dlss_vk_shutdown", Close);
        let close = function!(c"zeph_dlss_vk_close", Close);
        let configuration = Configuration::load(&library, c"zeph_dlss_vk_configure_v1", settings)?;
        let project_id = identity.project_id.map(|uuid| {
            let mut buffer = [0; 37];
            uuid.hyphenated().encode_lower(&mut buffer[..36]);
            buffer
        });
        let application_id = identity.application_id.unwrap_or(0);
        ensure!(
            project_id.is_some() || application_id != 0,
            "Vulkan DLSS requires a project ID or NVIDIA application ID"
        );
        let session = NonNull::new(unsafe {
            open(
                path.as_ptr(),
                project_id.as_ref().map_or(null(), |uuid| uuid.as_ptr()),
                concat!("Zeph3D ", env!("CARGO_PKG_VERSION"), "\0").as_ptr(),
                application_id,
            )
        })
        .context("initialize the signed Vulkan Streamline runtime")?;
        let native = Self {
            lease: Arc::new(Lease {
                session,
                close,
                _library: library,
            }),
            proc,
            supported,
            resize,
            evaluate,
            shutdown,
            interposer,
            settings,
        };
        if let Some(configuration) = configuration {
            unsafe { configuration.apply(session) }?;
        }
        Ok(native)
    }

    fn session(&self) -> *mut c_void {
        self.lease.session.as_ptr()
    }

    pub(crate) fn instance(&self, validation: bool) -> Result<wgpu::Instance> {
        let entry = unsafe { ash::Entry::load_from(&self.interposer) }
            .context("load Streamline Vulkan dispatch")?;
        let proc = unsafe { (self.proc)(self.session()) }.context("missing Vulkan dispatch")?;
        ensure!(
            std::ptr::fn_addr_eq(proc, entry.static_fn().get_instance_proc_addr),
            "Vulkan loader does not match the Streamline proxy"
        );
        let version =
            unsafe { entry.try_enumerate_instance_version() }?.unwrap_or(vk::API_VERSION_1_0);
        ensure!(
            version >= vk::API_VERSION_1_3,
            "Vulkan DLSS requires Vulkan 1.3"
        );
        let version = vk::API_VERSION_1_3;
        let mut flags = wgpu::InstanceFlags::default();
        flags.set(wgpu::InstanceFlags::VALIDATION, validation);
        flags.set(wgpu::InstanceFlags::DEBUG, validation);
        let extensions = HalInstance::desired_extensions(&entry, version, flags)?;
        let names: Vec<_> = extensions.iter().map(|name| name.as_ptr()).collect();
        let layers = validation_layers(&entry, validation)?;
        let app = vk::ApplicationInfo::default()
            .application_name(c"Zeph3D")
            .api_version(version);
        let mut messenger = debug_info();
        let debug = validation && extensions.contains(&ash::ext::debug_utils::NAME);
        let mut info = vk::InstanceCreateInfo::default()
            .application_info(&app)
            .enabled_extension_names(&names)
            .enabled_layer_names(&layers);
        if debug {
            info = info.push_next(&mut messenger);
        }
        let raw =
            unsafe { entry.create_instance(&info, None) }.context("create proxy VkInstance")?;
        let debug = if debug {
            let extension = ash::ext::debug_utils::Instance::new(&entry, &raw);
            match unsafe { extension.create_debug_utils_messenger(&debug_info(), None) } {
                Ok(messenger) => Some((extension, messenger)),
                Err(error) => {
                    unsafe { raw.destroy_instance(None) };
                    return Err(error).context("create Vulkan validation messenger");
                }
            }
        } else {
            None
        };
        let lease = self.lease.clone();
        let raw_to_destroy = raw.clone();
        let dispose = move || {
            if let Some((extension, messenger)) = debug {
                unsafe { extension.destroy_debug_utils_messenger(messenger, None) };
            }
            unsafe { raw_to_destroy.destroy_instance(None) };
            drop(lease);
        };
        let hal = unsafe {
            HalInstance::from_raw(
                entry,
                raw,
                version,
                0,
                None,
                extensions,
                flags,
                Default::default(),
                false,
                Some(Box::new(dispose)),
            )
        }?;
        Ok(unsafe { wgpu::Instance::from_hal::<Vulkan>(hal) })
    }

    pub(crate) fn check_adapter(&self, adapter: &wgpu::Adapter) -> Result<()> {
        ensure!(
            adapter.get_info().vendor == 0x10de,
            "DLSS requires an NVIDIA adapter"
        );
        let physical = unsafe { adapter.as_hal::<Vulkan>() }
            .context("get the Vulkan physical device")?
            .raw_physical_device();
        ensure!(
            unsafe { (self.supported)(self.session(), physical.as_raw() as *mut c_void) },
            "Vulkan DLSS is unavailable on this adapter"
        );
        Ok(())
    }

    pub(crate) fn dimensions(&mut self, output: Extent) -> Result<Extent> {
        let mut input = Extent::default();
        ensure!(
            unsafe {
                (self.resize)(
                    self.session(),
                    output.width,
                    output.height,
                    &mut input.width,
                    &mut input.height,
                )
            } && input.has_area(),
            "configure Vulkan DLSS {}",
            self.settings.mode.label()
        );
        Ok(input)
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        unsafe { (self.shutdown)(self.session()) };
    }
}

fn validation_layers(entry: &ash::Entry, validation: bool) -> Result<Vec<*const std::ffi::c_char>> {
    let layer = c"VK_LAYER_KHRONOS_validation";
    if !validation {
        return Ok(Vec::new());
    }
    let layers = unsafe { entry.enumerate_instance_layer_properties() }?;
    if layers
        .iter()
        .any(|entry| entry.layer_name_as_c_str() == Ok(layer))
    {
        Ok(vec![layer.as_ptr()])
    } else {
        eprintln!("Vulkan validation requested, but the Khronos validation layer is unavailable");
        Ok(Vec::new())
    }
}

fn debug_info() -> vk::DebugUtilsMessengerCreateInfoEXT<'static> {
    vk::DebugUtilsMessengerCreateInfoEXT::default()
        .message_severity(
            vk::DebugUtilsMessageSeverityFlagsEXT::WARNING
                | vk::DebugUtilsMessageSeverityFlagsEXT::ERROR,
        )
        .message_type(
            vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
        )
        .pfn_user_callback(Some(debug_message))
}

unsafe extern "system" fn debug_message(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    _: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    _: *mut c_void,
) -> vk::Bool32 {
    if let Some(message) = unsafe { data.as_ref() }.map(|data| data.p_message)
        && !message.is_null()
    {
        eprintln!(
            "Vulkan {severity:?}: {}",
            unsafe { CStr::from_ptr(message) }.to_string_lossy()
        );
    }
    vk::FALSE
}

#[repr(C)]
struct Image {
    image: u64,
    view: u64,
    width: u32,
    height: u32,
    format: u32,
    layout: u32,
    flags: u32,
    usage: u32,
}

impl Image {
    fn new(index: usize, texture: &wgpu::Texture, view: &wgpu::TextureView) -> Result<Self> {
        let image = unsafe {
            texture
                .as_hal::<Vulkan>()
                .map(|texture| texture.raw_handle())
        }
        .context("get the Vulkan DLSS texture")?;
        let view = unsafe { view.as_hal::<Vulkan>().map(|view| view.raw_handle()) }
            .context("get the Vulkan DLSS texture view")?;
        let format = match texture.format() {
            wgpu::TextureFormat::Rgba16Float => vk::Format::R16G16B16A16_SFLOAT,
            wgpu::TextureFormat::Rg16Float => vk::Format::R16G16_SFLOAT,
            wgpu::TextureFormat::R32Float => vk::Format::R32_SFLOAT,
            _ => anyhow::bail!("unsupported Vulkan DLSS texture format"),
        };
        let layout = if index == 3 {
            vk::ImageLayout::GENERAL
        } else {
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
        };
        let mut usage = vk::ImageUsageFlags::SAMPLED;
        for (wgpu, vulkan) in [
            (
                wgpu::TextureUsages::RENDER_ATTACHMENT,
                vk::ImageUsageFlags::COLOR_ATTACHMENT,
            ),
            (
                wgpu::TextureUsages::STORAGE_BINDING,
                vk::ImageUsageFlags::STORAGE,
            ),
            (
                wgpu::TextureUsages::COPY_SRC,
                vk::ImageUsageFlags::TRANSFER_SRC,
            ),
            (
                wgpu::TextureUsages::COPY_DST,
                vk::ImageUsageFlags::TRANSFER_DST,
            ),
        ] {
            if texture.usage().contains(wgpu) {
                usage |= vulkan;
            }
        }
        Ok(Self {
            image: image.as_raw(),
            view: view.as_raw(),
            width: texture.width(),
            height: texture.height(),
            format: format.as_raw() as u32,
            layout: layout.as_raw() as u32,
            flags: 0,
            usage: usage.as_raw(),
        })
    }
}

pub(crate) struct Upscaler {
    native: Native,
    dlss: Dlss,
    output: Extent,
    evaluations: u32,
}

impl Upscaler {
    pub(crate) fn new(native: Native, dlss: Dlss, output: Extent) -> Self {
        Self {
            native,
            dlss,
            output,
            evaluations: 0,
        }
    }

    pub(crate) fn input(&self) -> Extent {
        self.dlss.buffers.input
    }
    pub(crate) fn output(&self) -> Extent {
        self.output
    }
    pub(crate) fn evaluations(&self) -> u32 {
        self.evaluations
    }

    pub(crate) fn resize(&mut self, render: &RenderDevice, output: Extent) -> Result<()> {
        if self.output != output {
            drain(&render.device)?;
            let input = self.native.dimensions(output)?;
            self.dlss.buffers = Buffers::new(render, input, output);
            self.output = output;
            self.native
                .settings
                .report_extent("Vulkan DLSS", true, input, output);
        }
        Ok(())
    }

    pub(crate) fn evaluate(
        &mut self,
        render: &RenderDevice,
        encoder: &mut wgpu::CommandEncoder,
        inputs: Inputs<'_>,
    ) -> Result<wgpu::TextureView> {
        self.dlss.prepare(render, encoder, &inputs);
        let [color, depth, motion, output] = self.dlss.buffers.textures(inputs.color);
        let textures = [color, depth, motion, output, &self.dlss.exposure];
        let views = textures.map(|texture| texture.create_view(&Default::default()));
        let mut tags = Vec::with_capacity(textures.len());
        for (index, (texture, view)) in textures.into_iter().zip(&views).enumerate() {
            tags.push(Image::new(index, texture, view)?);
        }

        // wgpu resource transitions and native recording require separate encoders.
        let create = || render.device.create_command_encoder(&Default::default());
        let mut native = create();
        let success = unsafe {
            native.as_hal_mut::<Vulkan, _, _>(|encoder| {
                encoder.is_some_and(|encoder| {
                    (self.native.evaluate)(
                        self.native.session(),
                        encoder.raw_handle().as_raw() as *mut c_void,
                        tags.as_ptr(),
                        inputs.camera,
                    )
                })
            })
        };
        ensure!(success, "evaluate Vulkan DLSS frame");
        let prepared = std::mem::replace(encoder, create());
        render.queue.submit([prepared.finish(), native.finish()]);
        let hdr = views[3].clone();
        render.queue.on_submitted_work_done(move || drop(views));
        self.evaluations = self.evaluations.wrapping_add(1);
        Ok(hdr)
    }
}
