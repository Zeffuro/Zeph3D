use std::{borrow::Cow, sync::OnceLock};

use zeph_rhi::Extent;

use super::{HDR_FORMAT, bind_group, surface::sample_pattern};

pub(super) fn scale(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Option<u32> {
    static SCALE: OnceLock<Option<u32>> = OnceLock::new();
    let scale = (*SCALE.get_or_init(|| match std::env::var("ZEPH_AO_METHOD").as_deref() {
        Ok("half") => Some(2),
        Ok("full") => Some(1),
        _ => None,
    }))?;
    let limits = device.limits();
    (limits.max_compute_invocations_per_workgroup >= 64
        && limits.max_compute_workgroup_size_x >= 8
        && limits.max_compute_workgroup_size_y >= 8
        && limits.max_storage_textures_per_shader_stage > 0
        && limits.max_sampled_textures_per_shader_stage >= 16
        && !super::compact_ao::requested()
        && adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::COMPUTE_SHADERS)
        && crate::attachments::supports_format(adapter, device, HDR_FORMAT, |format| {
            format.allowed_usages.contains(
                wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            ) && format
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::STORAGE_WRITE_ONLY)
        }))
    .then_some(scale)
}

pub(super) fn sampling(scale: Option<u32>, src: Cow<'static, str>) -> Cow<'static, str> {
    match scale {
        Some(scale) => filter(&src, scale).into(),
        None => src,
    }
}

fn filter(src: &str, scale: u32) -> String {
    let source = src
        .replace("return ambient_visibility(surface);", "if blended { return inline_ambient_visibility(surface); } return ambient_visibility(surface);")
        .replace("@group(2) @binding(1) var ao_surface_depth", "@group(2) @binding(2) var ao_surface_depth")
        .replace("fn ambient_visibility(", "fn inline_ambient_visibility(")
        .replacen("return vec4<f32>(vertex.position, 1.0);",
            "return vec4f(vertex.position, encode_receiver(vertex.normal));",1)
        .replacen("return vec4<f32>(vertex.position, 1.0);",
            "return vec4f(vertex.position, encode_receiver(hdr_normal_direction(vertex, front) * vertex.normal_roughness.xyz));",1);
    format!(
        "{source}\nconst AO_SCALE = {scale}u;\n{}",
        include_str!("../../shaders/lighting/ao_filter.wgsl")
    )
}

fn resolve(scale: u32) -> String {
    let source = sample_pattern(zeph_rhi::LIGHTING_BASE_SHADER).replace(
        "@group(2) @binding(0) var surface_position",
        "@group(0) @binding(1) var surface_position",
    );
    format!(
        "{source}\nconst AO_SCALE = {scale}u;\n{}",
        include_str!("../../shaders/lighting/ao_resolve.wgsl")
    )
}

pub(super) struct ScreenAo {
    scale: u32,
    pipeline: wgpu::ComputePipeline,
    uniforms: wgpu::Buffer,
    group: wgpu::BindGroup,
    pub(super) resolved: wgpu::TextureView,
}

impl ScreenAo {
    pub(super) fn new(
        device: &wgpu::Device,
        uniforms: &wgpu::Buffer,
        position: &wgpu::TextureView,
        extent: Extent,
        scale: u32,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Screen AO"),
            source: wgpu::ShaderSource::Wgsl(resolve(scale).into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Screen AO"),
            layout: None,
            module: &module,
            entry_point: Some("resolve_ao"),
            compilation_options: Default::default(),
            cache: None,
        });
        let (resolved, group) = targets(device, &pipeline, uniforms, position, extent, scale);
        Self {
            scale,
            pipeline,
            uniforms: uniforms.clone(),
            group,
            resolved,
        }
    }

    pub(super) fn resized(
        &self,
        device: &wgpu::Device,
        position: &wgpu::TextureView,
        extent: Extent,
    ) -> Self {
        let (resolved, group) = targets(
            device,
            &self.pipeline,
            &self.uniforms,
            position,
            extent,
            self.scale,
        );
        Self {
            scale: self.scale,
            pipeline: self.pipeline.clone(),
            uniforms: self.uniforms.clone(),
            group,
            resolved,
        }
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        writes: Option<wgpu::ComputePassTimestampWrites<'_>>,
    ) {
        let size = self.resolved.texture().size();
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Screen AO"),
            timestamp_writes: writes,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.dispatch_workgroups(size.width.div_ceil(8), size.height.div_ceil(8), 1);
    }
}

fn targets(
    device: &wgpu::Device,
    pipeline: &wgpu::ComputePipeline,
    uniforms: &wgpu::Buffer,
    position: &wgpu::TextureView,
    extent: Extent,
    scale: u32,
) -> (wgpu::TextureView, wgpu::BindGroup) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Resolved ambient visibility"),
        size: wgpu::Extent3d {
            width: extent.width.div_ceil(scale),
            height: extent.height.div_ceil(scale),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let group = bind_group(
        device,
        "Resolve ambient visibility",
        &pipeline.get_bind_group_layout(0),
        &[
            uniforms.as_entire_binding(),
            wgpu::BindingResource::TextureView(position),
            wgpu::BindingResource::TextureView(&view),
        ],
    );
    (view, group)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn screen_ao_validates_both_resolutions_and_material_variants() {
    use wgpu::naga::{
        front::wgsl,
        valid::{Capabilities, ValidationFlags, Validator},
    };
    let validate = |source: &str| {
        let module = wgsl::parse_str(source).unwrap();
        Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .unwrap();
    };
    for scale in [1, 2] {
        validate(&resolve(scale));
        for base in [zeph_rhi::LIGHTING_BASE_SHADER, zeph_rhi::LIGHTING_SHADER] {
            let shader = filter(base, scale);
            assert_eq!(shader.matches("encode_receiver(").count(), 3);
            assert!(shader.contains("if blended { return inline_ambient_visibility(surface); }"));
            validate(&shader);
            let indexed = [
                shader.as_str(),
                zeph_rhi::INDEXED_HDR_WGSL,
                include_str!("../../shaders/visibility/indexed_hdr.wgsl"),
            ]
            .join("\n");
            validate(&indexed);
        }
    }
}
