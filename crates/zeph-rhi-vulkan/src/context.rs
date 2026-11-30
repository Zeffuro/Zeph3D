use std::{
    ffi::{CStr, c_void},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use ash::{Entry, Instance, vk};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::Window;
use zeph_rhi::Options;

pub(crate) const DEPTH_FORMAT: vk::Format = vk::Format::D32_SFLOAT;
pub(crate) const OFFSCREEN_FORMAT: vk::Format = vk::Format::R8G8B8A8_SRGB;
pub(crate) const OFFSCREEN_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw() | vk::ImageUsageFlags::TRANSFER_SRC.as_raw(),
);

pub(crate) fn submission_retired(result: ash::prelude::VkResult<()>) -> bool {
    matches!(result, Ok(()) | Err(vk::Result::ERROR_DEVICE_LOST))
}

const VALIDATION_LAYER: &CStr = c"VK_LAYER_KHRONOS_validation";
// The KHR promotion uses the same feature and present-fence structs as EXT.
const KHR_SURFACE_MAINTENANCE: &CStr = c"VK_KHR_surface_maintenance1";
const KHR_SWAPCHAIN_MAINTENANCE: &CStr = c"VK_KHR_swapchain_maintenance1";

struct InstanceOwner {
    handle: Instance,
    debug: Option<(ash::ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>,
    validation_errors: Arc<AtomicUsize>,
    surface_maintenance_ext: bool,
    surface_maintenance_khr: bool,
    entry: Entry,
}

impl InstanceOwner {
    fn new(window: Option<&Window>, options: Options) -> Result<Self> {
        let entry = unsafe { Entry::load() }.context("load the Vulkan driver")?;
        let available_extensions = unsafe { entry.enumerate_instance_extension_properties(None) }?;
        let has_extension = |name| {
            available_extensions
                .iter()
                .any(|extension| extension.extension_name_as_c_str().ok() == Some(name))
        };
        let surface_capabilities2 = has_extension(ash::khr::get_surface_capabilities2::NAME);
        let surface_maintenance_ext =
            surface_capabilities2 && has_extension(ash::ext::surface_maintenance1::NAME);
        let surface_maintenance_khr =
            surface_capabilities2 && has_extension(KHR_SURFACE_MAINTENANCE);
        let mut extensions = Vec::new();
        if let Some(window) = window {
            extensions.extend_from_slice(ash_window::enumerate_required_extensions(
                window.display_handle()?.as_raw(),
            )?);
            if surface_maintenance_ext || surface_maintenance_khr {
                extensions.push(ash::khr::get_surface_capabilities2::NAME.as_ptr());
            }
            if surface_maintenance_ext {
                extensions.push(ash::ext::surface_maintenance1::NAME.as_ptr());
            }
            if surface_maintenance_khr {
                extensions.push(KHR_SURFACE_MAINTENANCE.as_ptr());
            }
        }
        let mut layers = Vec::new();
        if options.validation {
            let available_layers = unsafe { entry.enumerate_instance_layer_properties() }?;
            ensure!(
                available_layers
                    .iter()
                    .any(|layer| layer.layer_name_as_c_str().ok() == Some(VALIDATION_LAYER)),
                "Vulkan validation requested, but VK_LAYER_KHRONOS_validation is unavailable"
            );
            ensure!(
                has_extension(ash::ext::debug_utils::NAME),
                "Vulkan validation requires VK_EXT_debug_utils"
            );
            layers.push(VALIDATION_LAYER.as_ptr());
            extensions.push(ash::ext::debug_utils::NAME.as_ptr());
        }

        let validation_errors = Arc::new(AtomicUsize::new(0));
        let mut debug_info = vk::DebugUtilsMessengerCreateInfoEXT::default()
            .message_severity(
                vk::DebugUtilsMessageSeverityFlagsEXT::WARNING
                    | vk::DebugUtilsMessageSeverityFlagsEXT::ERROR,
            )
            .message_type(
                vk::DebugUtilsMessageTypeFlagsEXT::GENERAL
                    | vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                    | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
            )
            .pfn_user_callback(Some(validation_message))
            .user_data(Arc::as_ptr(&validation_errors).cast_mut().cast());
        let app = vk::ApplicationInfo::default()
            .application_name(c"Zeph3D")
            .api_version(vk::API_VERSION_1_3);
        let mut info = vk::InstanceCreateInfo::default()
            .application_info(&app)
            .enabled_extension_names(&extensions)
            .enabled_layer_names(&layers);
        if options.validation {
            info = info.push_next(&mut debug_info);
        }
        let handle =
            unsafe { entry.create_instance(&info, None) }.context("create Vulkan 1.3 instance")?;
        let mut owner = Self {
            handle,
            debug: None,
            validation_errors,
            surface_maintenance_ext,
            surface_maintenance_khr,
            entry,
        };
        if options.validation {
            let loader = ash::ext::debug_utils::Instance::new(&owner.entry, &owner.handle);
            let messenger = unsafe { loader.create_debug_utils_messenger(&debug_info, None) }?;
            owner.debug = Some((loader, messenger));
        }
        Ok(owner)
    }
}

impl Drop for InstanceOwner {
    fn drop(&mut self) {
        unsafe {
            if let Some((loader, messenger)) = &self.debug {
                loader.destroy_debug_utils_messenger(*messenger, None);
            }
            self.handle.destroy_instance(None);
        }
    }
}

unsafe extern "system" fn validation_message(
    severity: vk::DebugUtilsMessageSeverityFlagsEXT,
    kind: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    errors: *mut c_void,
) -> vk::Bool32 {
    let data = unsafe { &*data };
    let message = unsafe { CStr::from_ptr(data.p_message) }.to_string_lossy();
    if severity.contains(vk::DebugUtilsMessageSeverityFlagsEXT::ERROR)
        && kind.intersects(
            vk::DebugUtilsMessageTypeFlagsEXT::VALIDATION
                | vk::DebugUtilsMessageTypeFlagsEXT::PERFORMANCE,
        )
    {
        unsafe { &*errors.cast::<AtomicUsize>() }.fetch_add(1, Ordering::Relaxed);
    }
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr().lock(),
        "Vulkan {severity:?} {kind:?}: {message}"
    );
    vk::FALSE
}

struct Surface {
    handle: vk::SurfaceKHR,
    loader: ash::khr::surface::Instance,
    window: Arc<Window>,
}

impl Surface {
    fn new(instance: &InstanceOwner, window: Arc<Window>) -> Result<Self> {
        let loader = ash::khr::surface::Instance::new(&instance.entry, &instance.handle);
        let handle = unsafe {
            ash_window::create_surface(
                &instance.entry,
                &instance.handle,
                window.display_handle()?.as_raw(),
                window.window_handle()?.as_raw(),
                None,
            )
        }
        .context("create Vulkan window surface")?;
        Ok(Self {
            handle,
            loader,
            window,
        })
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe { self.loader.destroy_surface(self.handle, None) };
    }
}

struct Candidate {
    physical: vk::PhysicalDevice,
    properties: vk::PhysicalDeviceProperties,
    queue_family: u32,
    timestamp_bits: u32,
    texture_compression_bc: bool,
    max_sampler_anisotropy: u16,
    maintenance_extension: Option<&'static CStr>,
}

impl Candidate {
    fn rank(&self) -> u8 {
        match self.properties.device_type {
            vk::PhysicalDeviceType::DISCRETE_GPU => 3,
            vk::PhysicalDeviceType::INTEGRATED_GPU => 2,
            vk::PhysicalDeviceType::VIRTUAL_GPU => 1,
            _ => 0,
        }
    }
}

fn select_device(
    owner: &InstanceOwner,
    surface: Option<&Surface>,
    options: Options,
) -> Result<Candidate> {
    let instance = &owner.handle;
    let mut candidates = Vec::new();
    for physical in unsafe { instance.enumerate_physical_devices() }? {
        let properties = unsafe { instance.get_physical_device_properties(physical) };
        if properties.api_version < vk::API_VERSION_1_3 {
            continue;
        }
        let depth =
            unsafe { instance.get_physical_device_format_properties(physical, DEPTH_FORMAT) };
        if !depth
            .optimal_tiling_features
            .contains(vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT)
        {
            continue;
        }
        let maintenance_extension = if surface.is_some() {
            let extensions = unsafe { instance.enumerate_device_extension_properties(physical) }?;
            let supports = |name| {
                extensions
                    .iter()
                    .any(|extension| extension.extension_name_as_c_str().ok() == Some(name))
            };
            if !supports(ash::khr::swapchain::NAME) {
                continue;
            }
            if owner.surface_maintenance_khr && supports(KHR_SWAPCHAIN_MAINTENANCE) {
                Some(KHR_SWAPCHAIN_MAINTENANCE)
            } else if owner.surface_maintenance_ext
                && supports(ash::ext::swapchain_maintenance1::NAME)
            {
                Some(ash::ext::swapchain_maintenance1::NAME)
            } else {
                None
            }
        } else {
            match unsafe {
                instance.get_physical_device_image_format_properties(
                    physical,
                    OFFSCREEN_FORMAT,
                    vk::ImageType::TYPE_2D,
                    vk::ImageTiling::OPTIMAL,
                    OFFSCREEN_USAGE,
                    vk::ImageCreateFlags::empty(),
                )
            } {
                Ok(_) => {}
                Err(vk::Result::ERROR_FORMAT_NOT_SUPPORTED) => continue,
                Err(error) => return Err(error).context("query Vulkan offscreen color format"),
            }
            None
        };
        let mut core = vk::PhysicalDeviceVulkan13Features::default();
        let mut present = vk::PhysicalDeviceSwapchainMaintenance1FeaturesEXT::default();
        let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut core);
        if maintenance_extension.is_some() {
            features = features.push_next(&mut present);
        }
        unsafe { instance.get_physical_device_features2(physical, &mut features) };
        let texture_compression_bc = features.features.texture_compression_bc == vk::TRUE;
        let max_sampler_anisotropy = if features.features.sampler_anisotropy == vk::TRUE {
            (properties.limits.max_sampler_anisotropy as u16).clamp(1, 16)
        } else {
            1
        };
        if core.dynamic_rendering == vk::FALSE || core.synchronization2 == vk::FALSE {
            continue;
        }
        let maintenance_extension =
            maintenance_extension.filter(|_| present.swapchain_maintenance1 == vk::TRUE);
        let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
        for (index, family) in families.iter().enumerate() {
            if !family.queue_flags.contains(vk::QueueFlags::GRAPHICS)
                || (options.gpu_timing && family.timestamp_valid_bits == 0)
            {
                continue;
            }
            if let Some(surface) = surface
                && !unsafe {
                    surface.loader.get_physical_device_surface_support(
                        physical,
                        index as u32,
                        surface.handle,
                    )
                }?
            {
                continue;
            }
            candidates.push(Candidate {
                physical,
                properties,
                queue_family: index as u32,
                timestamp_bits: family.timestamp_valid_bits,
                texture_compression_bc,
                max_sampler_anisotropy,
                maintenance_extension,
            });
            break;
        }
    }
    candidates.into_iter().max_by_key(Candidate::rank).with_context(|| {
        if surface.is_some() {
            "no Vulkan 1.3 adapter supports the required graphics, depth, presentation and requested timing. Try --backend wgpu."
        } else {
            "no Vulkan 1.3 adapter supports the required offscreen color, depth and requested timing"
        }
    })
}

pub(crate) struct Gpu {
    pub device: ash::Device,
    swapchain: Option<ash::khr::swapchain::Device>,
    pub present_fences: bool,
    pub queue: vk::Queue,
    pub queue_family: u32,
    pub timestamp_bits: u32,
    pub timestamp_period: f64,
    pub name: String,
    pub driver_info: String,
    pub texture_compression_bc: bool,
    pub max_sampler_anisotropy: u16,
    physical: vk::PhysicalDevice,
    memory: vk::PhysicalDeviceMemoryProperties,
    surface: Option<Surface>,
    instance: InstanceOwner,
}

impl Gpu {
    pub fn new(window: Arc<Window>, options: Options) -> Result<Self> {
        Self::create(Some(window), options)
    }

    pub fn new_headless(options: Options) -> Result<Self> {
        Self::create(None, options)
    }

    fn create(window: Option<Arc<Window>>, options: Options) -> Result<Self> {
        let owner = InstanceOwner::new(window.as_deref(), options)?;
        let surface = window
            .map(|window| Surface::new(&owner, window))
            .transpose()?;
        let instance = &owner.handle;
        let selected = select_device(&owner, surface.as_ref(), options)?;
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(selected.queue_family)
            .queue_priorities(&[1.0])];
        let mut extensions = Vec::new();
        if surface.is_some() {
            extensions.push(ash::khr::swapchain::NAME.as_ptr());
        }
        if let Some(name) = selected.maintenance_extension {
            extensions.push(name.as_ptr());
        }
        let mut core = vk::PhysicalDeviceVulkan13Features::default()
            .dynamic_rendering(true)
            .synchronization2(true);
        let mut present = vk::PhysicalDeviceSwapchainMaintenance1FeaturesEXT::default()
            .swapchain_maintenance1(true);
        let features = vk::PhysicalDeviceFeatures::default()
            .texture_compression_bc(selected.texture_compression_bc)
            .sampler_anisotropy(selected.max_sampler_anisotropy > 1);
        let mut info = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queues)
            .enabled_extension_names(&extensions)
            .enabled_features(&features)
            .push_next(&mut core);
        if selected.maintenance_extension.is_some() {
            info = info.push_next(&mut present);
        }
        let name = selected
            .properties
            .device_name_as_c_str()?
            .to_string_lossy()
            .into_owned();
        let mut driver = vk::PhysicalDeviceDriverProperties::default();
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut driver);
        unsafe { instance.get_physical_device_properties2(selected.physical, &mut properties) };
        let driver_info = format!(
            "{} {} (Vulkan {:#x})",
            driver.driver_name_as_c_str()?.to_string_lossy(),
            driver.driver_info_as_c_str()?.to_string_lossy(),
            selected.properties.driver_version,
        );
        let device = unsafe { instance.create_device(selected.physical, &info, None) }
            .context("create Vulkan GPU device")?;
        let swapchain = surface
            .as_ref()
            .map(|_| ash::khr::swapchain::Device::new(instance, &device));
        let queue = unsafe { device.get_device_queue(selected.queue_family, 0) };
        let memory = unsafe { instance.get_physical_device_memory_properties(selected.physical) };
        let gpu = Self {
            device,
            swapchain,
            present_fences: selected.maintenance_extension.is_some(),
            queue,
            memory,
            surface,
            instance: owner,
            name,
            driver_info,
            texture_compression_bc: selected.texture_compression_bc,
            max_sampler_anisotropy: selected.max_sampler_anisotropy,
            queue_family: selected.queue_family,
            physical: selected.physical,
            timestamp_bits: selected.timestamp_bits,
            timestamp_period: f64::from(selected.properties.limits.timestamp_period),
        };
        gpu.check_validation()?;
        Ok(gpu)
    }

    pub fn surface_handle(&self) -> vk::SurfaceKHR {
        self.surface().handle
    }

    fn surface(&self) -> &Surface {
        self.surface
            .as_ref()
            .expect("Vulkan presentation has a surface")
    }

    pub fn swapchain(&self) -> &ash::khr::swapchain::Device {
        self.swapchain
            .as_ref()
            .expect("Vulkan presentation has a swapchain")
    }

    pub fn prepare_present(&self) {
        self.surface().window.pre_present_notify();
    }

    pub fn surface_capabilities(&self) -> Result<vk::SurfaceCapabilitiesKHR> {
        Ok(unsafe {
            self.surface()
                .loader
                .get_physical_device_surface_capabilities(self.physical, self.surface_handle())
        }?)
    }

    pub fn surface_formats(&self) -> Result<Vec<vk::SurfaceFormatKHR>> {
        Ok(unsafe {
            self.surface()
                .loader
                .get_physical_device_surface_formats(self.physical, self.surface_handle())
        }?)
    }

    pub fn supports_immediate_presentation(&self) -> Result<bool> {
        let modes = unsafe {
            self.surface()
                .loader
                .get_physical_device_surface_present_modes(self.physical, self.surface_handle())
        }?;
        Ok(modes.contains(&vk::PresentModeKHR::IMMEDIATE))
    }

    pub fn memory_type(&self, compatible: u32, flags: vk::MemoryPropertyFlags) -> Result<u32> {
        (0..self.memory.memory_type_count)
            .find(|&index| {
                compatible & (1 << index) != 0
                    && self.memory.memory_types[index as usize]
                        .property_flags
                        .contains(flags)
            })
            .with_context(|| format!("Vulkan memory type unavailable for {flags:?}"))
    }

    pub fn memory_flags(&self, memory_type: u32) -> vk::MemoryPropertyFlags {
        self.memory.memory_types[memory_type as usize].property_flags
    }

    pub fn image_format_properties(
        &self,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
    ) -> ash::prelude::VkResult<vk::ImageFormatProperties> {
        self.image_format_properties_with_flags(format, usage, vk::ImageCreateFlags::empty())
    }

    pub fn image_format_properties_with_flags(
        &self,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
        flags: vk::ImageCreateFlags,
    ) -> ash::prelude::VkResult<vk::ImageFormatProperties> {
        unsafe {
            self.instance
                .handle
                .get_physical_device_image_format_properties(
                    self.physical,
                    format,
                    vk::ImageType::TYPE_2D,
                    vk::ImageTiling::OPTIMAL,
                    usage,
                    flags,
                )
        }
    }

    pub fn supports_attachment_blend(&self, format: vk::Format) -> bool {
        self.optimal_format_features(format)
            .contains(vk::FormatFeatureFlags::COLOR_ATTACHMENT_BLEND)
    }

    pub fn optimal_format_features(&self, format: vk::Format) -> vk::FormatFeatureFlags {
        unsafe {
            self.instance
                .handle
                .get_physical_device_format_properties(self.physical, format)
        }
        .optimal_tiling_features
    }

    pub(crate) fn physical_limits(&self) -> vk::PhysicalDeviceLimits {
        unsafe {
            self.instance
                .handle
                .get_physical_device_properties(self.physical)
        }
        .limits
    }

    pub fn has_compute_queue(&self) -> bool {
        let families = unsafe {
            self.instance
                .handle
                .get_physical_device_queue_family_properties(self.physical)
        };
        families[self.queue_family as usize]
            .queue_flags
            .contains(vk::QueueFlags::COMPUTE)
    }

    pub fn framebuffer_sample_counts(&self) -> vk::SampleCountFlags {
        let limits = self.physical_limits();
        limits.framebuffer_color_sample_counts & limits.framebuffer_depth_sample_counts
    }

    pub fn check_validation(&self) -> Result<()> {
        let count = self.validation_errors().load(Ordering::Relaxed);
        ensure!(count == 0, "Vulkan validation reported {count} error(s)");
        Ok(())
    }

    pub fn validation_errors(&self) -> &Arc<AtomicUsize> {
        &self.instance.validation_errors
    }

    pub fn wait_fence(&self, fence: vk::Fence) -> ash::prelude::VkResult<()> {
        match unsafe { self.device.wait_for_fences(&[fence], true, u64::MAX) } {
            Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY | vk::Result::ERROR_OUT_OF_DEVICE_MEMORY) => {
                // Allocation failure leaves the fence state unknown.
                while !unsafe { self.device.get_fence_status(fence) }? {
                    thread::sleep(Duration::from_millis(1));
                }
                Ok(())
            }
            result => result,
        }
    }

    pub fn wait_submission(&self, fence: vk::Fence) -> ash::prelude::VkResult<()> {
        let result = unsafe { self.device.wait_for_fences(&[fence], true, u64::MAX) };
        if submission_retired(result) {
            return result;
        }
        self.recover_submission(fence)
    }

    pub fn recover_submission(&self, fence: vk::Fence) -> ash::prelude::VkResult<()> {
        match unsafe { self.device.get_fence_status(fence) } {
            Ok(true) => return Ok(()),
            Err(error @ vk::Result::ERROR_DEVICE_LOST) => return Err(error),
            _ => {}
        }
        let idle = unsafe { self.device.queue_wait_idle(self.queue) };
        if submission_retired(idle) {
            return idle;
        }
        unsafe { self.device.device_wait_idle() }
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe { self.device.destroy_device(None) };
    }
}
