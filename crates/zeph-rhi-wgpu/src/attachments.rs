use zeph_rhi::{AntiAliasing, Extent};

pub(super) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub(super) const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

pub(super) fn negotiate(
    requested: AntiAliasing,
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    color: wgpu::TextureFormat,
) -> AntiAliasing {
    if matches!(requested, AntiAliasing::Off | AntiAliasing::Taa) {
        return AntiAliasing::Off;
    }

    use wgpu::TextureFormatFeatureFlags as Flags;
    if requested == AntiAliasing::Fxaa {
        return if color.sample_type(None, Some(device.features()))
            == Some(wgpu::TextureSampleType::Float { filterable: true })
            && supports_format(adapter, device, color, |features| {
                features.allowed_usages.contains(super::fxaa::USAGE)
                    && features.flags.contains(Flags::FILTERABLE)
            }) {
            AntiAliasing::Fxaa
        } else {
            AntiAliasing::Off
        };
    }

    let supports = |format, flags| {
        supports_format(adapter, device, format, |features| {
            features
                .allowed_usages
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
                && features.flags.contains(flags)
        })
    };
    let resolve = Flags::MULTISAMPLE_X4 | Flags::MULTISAMPLE_RESOLVE;
    if supports(color, resolve)
        && supports(HDR_FORMAT, resolve)
        && supports(DEPTH_FORMAT, Flags::MULTISAMPLE_X4)
    {
        AntiAliasing::Msaa4x
    } else {
        AntiAliasing::Off
    }
}

pub(super) fn supports_format(
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    supports: impl Fn(wgpu::TextureFormatFeatures) -> bool,
) -> bool {
    use wgpu::{DownlevelFlags, Features};
    let features = device.features();
    let native_features = features.contains(Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(DownlevelFlags::WEBGPU_TEXTURE_FORMAT_SUPPORT);
    supports(adapter.get_texture_format_features(format))
        && (native_features || supports(format.guaranteed_format_features(features)))
}

pub(super) fn sample_count(anti_aliasing: AntiAliasing) -> u32 {
    match anti_aliasing {
        AntiAliasing::Off | AntiAliasing::Fxaa | AntiAliasing::Taa => 1,
        AntiAliasing::Msaa4x => 4,
    }
}

pub(super) fn attachment(
    device: &wgpu::Device,
    label: &str,
    extent: Extent,
    format: wgpu::TextureFormat,
    sample_count: u32,
    usage: wgpu::TextureUsages,
) -> wgpu::TextureView {
    attachment_texture(device, label, extent, format, sample_count, usage)
        .create_view(&Default::default())
}

pub(super) fn attachment_texture(
    device: &wgpu::Device,
    label: &str,
    extent: Extent,
    format: wgpu::TextureFormat,
    sample_count: u32,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: extent.width,
            height: extent.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

pub(super) fn color_attachment<'a>(
    output: &'a wgpu::TextureView,
    multisampled: Option<&'a wgpu::TextureView>,
    clear: wgpu::Color,
) -> wgpu::RenderPassColorAttachment<'a> {
    let (view, resolve_target, store) = match multisampled {
        Some(view) => (view, Some(output), wgpu::StoreOp::Discard),
        None => (output, None, wgpu::StoreOp::Store),
    };
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(clear),
            store,
        },
    }
}
