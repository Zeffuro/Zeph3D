use std::{borrow::Cow, sync::OnceLock};

use anyhow::Result;
use zeph_rhi::{INDEXED_HDR_WGSL, LightingFrame};

use super::{
    super::{compact_ao, lighting_source},
    Pipelines,
};
use crate::gpu_errors;

#[derive(Default)]
pub(super) struct Cache {
    variants: [Option<Box<Shading>>; 2],
    active: usize,
}

pub(super) struct Shading {
    pub(super) shader: wgpu::ShaderModule,
    pub(super) cameras: [[CameraShades; 2]; 4],
    pub(super) blends: [[[Option<wgpu::RenderPipeline>; 2]; 2]; 2],
}

#[derive(Default)]
pub(super) struct CameraShades {
    pub(super) shades: [Option<Pipelines>; 3],
    pub(super) solid_shades: [Option<wgpu::RenderPipeline>; 3],
    pub(super) coverage: [Option<wgpu::RenderPipeline>; 2],
}

impl Cache {
    pub(super) fn initialized(&self) -> bool {
        self.variants.iter().any(Option::is_some)
    }

    pub(super) fn active(&self) -> &Shading {
        self.variants[self.active]
            .as_deref()
            .expect("prepared indexed shading")
    }

    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        lighting: &LightingFrame<'_>,
        screen_scale: Option<u32>,
        compact: bool,
        ray: bool,
        decals: bool,
    ) -> Result<&mut Shading> {
        static GENERAL: OnceLock<bool> = OnceLock::new();
        let general = *GENERAL.get_or_init(|| {
            std::env::var_os("ZEPH_INDEXED_SHADING").is_some_and(|s| s == "general")
        });
        let lit =
            !general && lighting.uniforms.settings[2] == 0.0 && lighting.material_decals.is_none();
        let index = usize::from(lit);
        let slot = &mut self.variants[index];
        if slot.is_none() {
            let source = lighting_source(screen_scale, ray, decals && !lit);
            let source = compact_ao::source(source, compact, &device.adapter_info());
            let shader = gpu_errors(device, "creating indexed HDR shader", || {
                device.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("Indexed HDR shader"),
                    source: wgpu::ShaderSource::Wgsl(indexed_source(source, lit).into()),
                })
            })?;
            *slot = Some(Box::new(Shading {
                shader,
                cameras: Default::default(),
                blends: Default::default(),
            }));
        }
        self.active = index;
        Ok(slot.as_deref_mut().unwrap())
    }
}

fn indexed_source(source: Cow<'static, str>, lit: bool) -> String {
    // Let shader compilers remove the diagnostic lighting branches before inlining.
    let source = if lit {
        Cow::Owned(source.replace("lighting.settings.z", "0.0"))
    } else {
        source
    };
    [
        source.as_ref(),
        INDEXED_HDR_WGSL,
        include_str!("../../../shaders/visibility/indexed_hdr.wgsl"),
    ]
    .join("\n")
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn indexed_lit_shader_validates_with_inline_and_screen_ao() {
    use wgpu::naga::{
        front::wgsl,
        valid::{Capabilities, ValidationFlags, Validator},
    };
    for scale in [None, Some(1), Some(2)] {
        for ray in [false, true] {
            let source = indexed_source(lighting_source(scale, ray, false), true);
            let module = wgsl::parse_str(&source).unwrap();
            Validator::new(ValidationFlags::all(), Capabilities::all())
                .validate(&module)
                .unwrap();
            assert!(module.global_variables.iter().all(|(_, var)| {
                var.binding
                    .as_ref()
                    .is_none_or(|b| b.group != 1 || !(6..=10).contains(&b.binding))
            }));
        }
    }
}
