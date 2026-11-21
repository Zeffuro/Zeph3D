use zeph_rhi::{AntiAliasing, Extent};

pub(super) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub(super) const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

pub(super) fn negotiate(
    requested: AntiAliasing,
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    color: wgpu::TextureFormat,
) -> AntiAliasing {
    if requested == AntiAliasing::Off {
        return AntiAliasing::Off;
    }

    use wgpu::{DownlevelFlags, Features, TextureFormatFeatureFlags as Flags};
    let features = device.features();
    let native_features = features.contains(Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(DownlevelFlags::WEBGPU_TEXTURE_FORMAT_SUPPORT);
    let supports = |format: wgpu::TextureFormat, flags| {
        let renderable = |format_features: wgpu::TextureFormatFeatures| {
            format_features
                .allowed_usages
                .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
                && format_features.flags.contains(flags)
        };
        renderable(adapter.get_texture_format_features(format))
            && (native_features || renderable(format.guaranteed_format_features(features)))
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

pub(super) fn sample_count(anti_aliasing: AntiAliasing) -> u32 {
    match anti_aliasing {
        AntiAliasing::Off => 1,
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
    device
        .create_texture(&wgpu::TextureDescriptor {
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
        .create_view(&Default::default())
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
