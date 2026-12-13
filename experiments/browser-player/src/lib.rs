#![cfg(target_arch = "wasm32")]

use std::mem::{size_of, size_of_val};
use std::sync::{Arc, Mutex};

use glam::{Mat4, Vec3};
use js_sys::{Function, Reflect};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;
use wgpu as gpu;

const WIDTH: u32 = 960;
const HEIGHT: u32 = 540;
const FLOATS_PER_VERTEX: usize = 8;
const VERTEX_STRIDE: u64 = size_of::<[f32; FLOATS_PER_VERTEX]>() as u64;
const VERTEX_ATTRIBUTES: [gpu::VertexAttribute; 3] =
    gpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x3];
const CAMERA_BYTES: u64 = size_of::<[f32; 16]>() as u64;
const DEPTH_FORMAT: gpu::TextureFormat = gpu::TextureFormat::Depth16Unorm;
const SCENE_MAX_BUFFER_BYTES: usize = 8 << 20;
const SCENE_MAX_TEXTURE_DIMENSION: u32 = 2048;

#[wasm_bindgen]
pub struct Renderer {
    surface: gpu::Surface<'static>,
    config: gpu::SurfaceConfiguration,
    device: gpu::Device,
    queue: gpu::Queue,
    pipeline: gpu::RenderPipeline,
    bind_group: gpu::BindGroup,
    vertex_buffer: gpu::Buffer,
    vertex_count: u32,
    camera_buffer: gpu::Buffer,
    depth_view: gpu::TextureView,
    surface_view_format: gpu::TextureFormat,
    failure: Arc<RenderFailure>,
}

#[wasm_bindgen]
pub async fn open_renderer(
    canvas: HtmlCanvasElement,
    vertices: Vec<f32>,
    texture_rgba: Vec<u8>,
    texture_width: u32,
    texture_height: u32,
    on_probe: Function,
) -> Result<Renderer, JsValue> {
    let window = web_sys::window();
    let secure_context = window
        .as_ref()
        .is_some_and(web_sys::Window::is_secure_context);
    let mut probe = Probe {
        on_probe,
        report: json!({
            "backend": "webgpu",
            "secureContext": secure_context,
            "adapterAvailable": null,
            "requiredFeatures": [],
            "requiredLimits": null,
            "adapterLimits": null,
            "adapterFeatures": null,
            "adapterName": null,
            "deviceLimits": null,
        }),
    };

    let required_limits = scene_limits(&vertices, &texture_rgba, texture_width, texture_height)
        .map_err(|message| probe.blocked("invalid_scene", message))?;
    probe.report["requiredLimits"] = limit_report(&required_limits);
    probe.emit("requirements")?;

    let Some(window) = window.filter(|_| secure_context) else {
        return Err(probe.blocked(
            "insecure_context",
            "WebGPU requires a secure browser context",
        ));
    };
    let browser_gpu = Reflect::get(window.navigator().as_ref(), &JsValue::from_str("gpu"))
        .map_err(|_| probe.blocked("webgpu_unavailable", "Could not query navigator.gpu"))?;
    if browser_gpu.is_null() || browser_gpu.is_undefined() {
        probe.report["adapterAvailable"] = json!(false);
        return Err(probe.blocked("webgpu_unavailable", "This browser does not expose WebGPU"));
    }

    let mut instance_desc = gpu::InstanceDescriptor::new_without_display_handle();
    instance_desc.backends = gpu::Backends::BROWSER_WEBGPU;
    let instance = gpu::Instance::new(instance_desc);
    let adapter = instance
        .request_adapter(&gpu::RequestAdapterOptions::default())
        .await
        .map_err(|error| {
            probe.report["adapterAvailable"] = json!(false);
            probe.blocked(
                "adapter_unavailable",
                format!("No WebGPU adapter is available. {error}"),
            )
        })?;

    let adapter_limits = adapter.limits();
    let adapter_features = adapter.features();
    let required_features = gpu::Features::empty();
    probe.report["adapterAvailable"] = json!(true);
    probe.report["adapterLimits"] = limit_report(&adapter_limits);
    probe.report["adapterFeatures"] = json!(
        adapter_features
            .iter_names()
            .map(|(name, _)| name)
            .collect::<Vec<_>>()
    );
    probe.report["adapterName"] = json!(adapter.get_info().name);
    probe.emit("adapter")?;

    require_limits(&required_limits, &adapter_limits)
        .map_err(|message| probe.blocked("adapter_limits", message))?;

    let surface = instance
        .create_surface(gpu::SurfaceTarget::Canvas(canvas))
        .map_err(|error| {
            probe.blocked(
                "surface",
                format!("Could not open the WebGPU canvas. {error}"),
            )
        })?;
    let mut config = surface
        .get_default_config(&adapter, WIDTH, HEIGHT)
        .ok_or_else(|| {
            probe.blocked(
                "surface",
                "The WebGPU canvas offered no usable configuration",
            )
        })?;
    let surface_view_format = config.format.add_srgb_suffix();
    if surface_view_format != config.format {
        config.view_formats.push(surface_view_format);
    }

    let (device, queue) = adapter
        .request_device(&gpu::DeviceDescriptor {
            label: Some("Zeph3D browser player"),
            required_features,
            required_limits: required_limits.clone(),
            ..Default::default()
        })
        .await
        .map_err(|error| {
            probe.blocked(
                "request_device",
                format!("WebGPU device creation failed. {error}"),
            )
        })?;
    let device_limits = device.limits();
    probe.report["deviceLimits"] = limit_report(&device_limits);
    require_limits(&required_limits, &device_limits)
        .map_err(|message| probe.blocked("device_limits", message))?;

    let failure = Arc::new(RenderFailure {
        message: Mutex::new(None),
        on_probe: probe.on_probe.clone(),
    });
    let device_loss = Arc::clone(&failure);
    device.set_device_lost_callback(move |reason, message| {
        device_loss.record(
            "device_lost",
            format!("WebGPU device was lost ({reason:?}). {message}"),
        );
    });
    let uncaptured_error = Arc::clone(&failure);
    device.on_uncaptured_error(Arc::new(move |error| {
        uncaptured_error.record("draw_error", format!("WebGPU draw failed. {error}"));
    }));

    let internal = device.push_error_scope(gpu::ErrorFilter::Internal);
    let out_of_memory = device.push_error_scope(gpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(gpu::ErrorFilter::Validation);
    surface.configure(&device, &config);
    let vertex_buffer = device.create_buffer(&gpu::BufferDescriptor {
        label: Some("Scene vertices"),
        size: size_of_val(vertices.as_slice()) as u64,
        usage: gpu::BufferUsages::VERTEX | gpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(&vertices));
    let camera_buffer = device.create_buffer(&gpu::BufferDescriptor {
        label: Some("View projection"),
        size: CAMERA_BYTES,
        usage: gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let scene_texture = texture(
        &device,
        "Scene texture",
        texture_width,
        texture_height,
        gpu::TextureFormat::Rgba8UnormSrgb,
        gpu::TextureUsages::TEXTURE_BINDING | gpu::TextureUsages::COPY_DST,
    );
    queue.write_texture(
        scene_texture.as_image_copy(),
        &texture_rgba,
        gpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(texture_width * 4),
            rows_per_image: Some(texture_height),
        },
        scene_texture.size(),
    );
    let sampler = device.create_sampler(&gpu::SamplerDescriptor {
        label: Some("Scene sampler"),
        address_mode_u: gpu::AddressMode::Repeat,
        address_mode_v: gpu::AddressMode::Repeat,
        mag_filter: gpu::FilterMode::Linear,
        min_filter: gpu::FilterMode::Linear,
        ..Default::default()
    });
    let depth_view = texture(
        &device,
        "Scene depth",
        WIDTH,
        HEIGHT,
        DEPTH_FORMAT,
        gpu::TextureUsages::RENDER_ATTACHMENT,
    )
    .create_view(&gpu::TextureViewDescriptor::default());

    let pipeline = scene_pipeline(&device, surface_view_format);
    let bind_group = device.create_bind_group(&gpu::BindGroupDescriptor {
        label: Some("Scene resources"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            gpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            },
            gpu::BindGroupEntry {
                binding: 1,
                resource: gpu::BindingResource::TextureView(
                    &scene_texture.create_view(&gpu::TextureViewDescriptor::default()),
                ),
            },
            gpu::BindGroupEntry {
                binding: 2,
                resource: gpu::BindingResource::Sampler(&sampler),
            },
        ],
    });

    let vertex_count = (vertices.len() / FLOATS_PER_VERTEX) as u32;
    drop(vertices);
    drop(texture_rgba);
    for scope in [validation.pop(), out_of_memory.pop(), internal.pop()] {
        if let Some(error) = scope.await {
            return Err(probe.blocked(
                "renderer_setup",
                format!("WebGPU scene setup failed. {error}"),
            ));
        }
    }
    if let Some(message) = failure.message() {
        return Err(probe.blocked("renderer_setup", message));
    }
    probe.report["surfaceFormat"] = json!(format!("{surface_view_format:?}"));
    probe.emit("ready")?;
    Ok(Renderer {
        surface,
        config,
        device,
        queue,
        pipeline,
        bind_group,
        vertex_buffer,
        vertex_count,
        camera_buffer,
        depth_view,
        surface_view_format,
        failure,
    })
}

#[wasm_bindgen]
impl Renderer {
    pub fn draw(&self, x: f32, z: f32, yaw: f32, pitch: f32) -> Result<bool, JsValue> {
        if let Some(message) = self.failure.message() {
            return Err(js_error(&message));
        }
        if ![x, z, yaw, pitch].iter().all(|value| value.is_finite()) {
            return Err(js_error("Camera position and angles must be finite"));
        }
        let (sin_yaw, cos_yaw) = yaw.sin_cos();
        let (sin_pitch, cos_pitch) = pitch.clamp(-1.55, 1.55).sin_cos();
        let forward = Vec3::new(sin_yaw * cos_pitch, sin_pitch, -cos_yaw * cos_pitch);
        let view = Mat4::look_to_rh(Vec3::new(x, 1.6, z), forward, Vec3::Y);
        let projection = Mat4::perspective_rh(
            60_f32.to_radians(),
            WIDTH as f32 / HEIGHT as f32,
            0.05,
            128.0,
        );
        let view_projection = projection * view;
        if !view_projection.is_finite() {
            return Err(js_error(
                "Camera position exceeds the renderer's numeric range",
            ));
        }

        let frame = match self.surface.get_current_texture() {
            gpu::CurrentSurfaceTexture::Success(frame) => frame,
            gpu::CurrentSurfaceTexture::Timeout | gpu::CurrentSurfaceTexture::Occluded => {
                return Ok(false);
            }
            gpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                drop(frame);
                self.surface.configure(&self.device, &self.config);
                return Ok(false);
            }
            gpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Ok(false);
            }
            gpu::CurrentSurfaceTexture::Lost => {
                return Err(js_error(
                    "The WebGPU canvas was lost. Reload the player to retry.",
                ));
            }
            gpu::CurrentSurfaceTexture::Validation => {
                return Err(js_error("WebGPU rejected the canvas frame"));
            }
        };
        let color_view = frame.texture.create_view(&gpu::TextureViewDescriptor {
            format: Some(self.surface_view_format),
            ..Default::default()
        });
        self.queue.write_buffer(
            &self.camera_buffer,
            0,
            bytemuck::bytes_of(&view_projection.to_cols_array()),
        );
        let mut encoder = self
            .device
            .create_command_encoder(&gpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                label: Some("Scene pass"),
                color_attachments: &[Some(gpu::RenderPassColorAttachment {
                    view: &color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: gpu::Operations {
                        load: gpu::LoadOp::Clear(gpu::Color {
                            r: 0.025,
                            g: 0.07,
                            b: 0.10,
                            a: 1.0,
                        }),
                        store: gpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(gpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(gpu::Operations {
                        load: gpu::LoadOp::Clear(1.0),
                        store: gpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            pass.draw(0..self.vertex_count, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        frame.present();
        Ok(true)
    }
}

fn scene_pipeline(device: &gpu::Device, format: gpu::TextureFormat) -> gpu::RenderPipeline {
    let shader = device.create_shader_module(gpu::ShaderModuleDescriptor {
        label: Some("Static textured scene"),
        source: gpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
    });
    device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
        label: Some("Scene pipeline"),
        layout: None,
        vertex: gpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[gpu::VertexBufferLayout {
                array_stride: VERTEX_STRIDE,
                step_mode: gpu::VertexStepMode::Vertex,
                attributes: &VERTEX_ATTRIBUTES,
            }],
        },
        primitive: gpu::PrimitiveState {
            cull_mode: Some(gpu::Face::Back),
            ..Default::default()
        },
        depth_stencil: Some(gpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(gpu::CompareFunction::Less),
            stencil: gpu::StencilState::default(),
            bias: gpu::DepthBiasState::default(),
        }),
        multisample: gpu::MultisampleState::default(),
        fragment: Some(gpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(gpu::ColorTargetState {
                format,
                blend: None,
                write_mask: gpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn texture(
    device: &gpu::Device,
    label: &str,
    width: u32,
    height: u32,
    format: gpu::TextureFormat,
    usage: gpu::TextureUsages,
) -> gpu::Texture {
    device.create_texture(&gpu::TextureDescriptor {
        label: Some(label),
        size: gpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: gpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn scene_limits(
    vertices: &[f32],
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<gpu::Limits, &'static str> {
    let vertex_bytes = size_of_val(vertices);
    if vertices.is_empty() || !vertices.len().is_multiple_of(3 * FLOATS_PER_VERTEX) {
        return Err(
            "The scene vertex buffer must contain complete triangles with eight floats per vertex",
        );
    }
    if vertex_bytes > SCENE_MAX_BUFFER_BYTES || vertices.iter().any(|value| !value.is_finite()) {
        return Err("The scene vertex buffer exceeds its size limit or contains non-finite values");
    }
    if !(1..=SCENE_MAX_TEXTURE_DIMENSION).contains(&width)
        || !(1..=SCENE_MAX_TEXTURE_DIMENSION).contains(&height)
        || rgba.len() != (width * height * 4) as usize
    {
        return Err(
            "The scene texture dimensions and RGBA8 byte count must agree and fit the texture limit",
        );
    }
    Ok(gpu::Limits {
        max_texture_dimension_2d: width.max(height).max(WIDTH).max(HEIGHT),
        max_bind_groups: 1,
        max_bindings_per_bind_group: 3,
        max_sampled_textures_per_shader_stage: 1,
        max_samplers_per_shader_stage: 1,
        max_uniform_buffers_per_shader_stage: 1,
        max_uniform_buffer_binding_size: CAMERA_BYTES,
        max_vertex_buffers: 1,
        max_buffer_size: (vertex_bytes as u64).max(CAMERA_BYTES),
        max_vertex_attributes: VERTEX_ATTRIBUTES.len() as u32,
        max_vertex_buffer_array_stride: VERTEX_STRIDE as u32,
        max_inter_stage_shader_variables: 2,
        max_color_attachments: 1,
        max_color_attachment_bytes_per_sample: 4,
        ..gpu::Limits::downlevel_defaults()
    })
}

fn require_limits(required: &gpu::Limits, available: &gpu::Limits) -> Result<(), String> {
    let mut unmet = Vec::new();
    required.check_limits_with_fail_fn(available, false, |name, required, available| {
        unmet.push(format!(
            "{name} requested {required}, available {available}"
        ));
    });
    if unmet.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "WebGPU limits cannot support this renderer. {}",
            unmet.join(", ")
        ))
    }
}

fn limit_report(limits: &gpu::Limits) -> Value {
    // These are the fields wgpu 29.0.4 forwards to GPUAdapter.requestDevice.
    json!({
        "maxTextureDimension1D": limits.max_texture_dimension_1d,
        "maxTextureDimension2D": limits.max_texture_dimension_2d,
        "maxTextureDimension3D": limits.max_texture_dimension_3d,
        "maxTextureArrayLayers": limits.max_texture_array_layers,
        "maxBindGroups": limits.max_bind_groups,
        "maxBindingsPerBindGroup": limits.max_bindings_per_bind_group,
        "maxDynamicUniformBuffersPerPipelineLayout": limits.max_dynamic_uniform_buffers_per_pipeline_layout,
        "maxDynamicStorageBuffersPerPipelineLayout": limits.max_dynamic_storage_buffers_per_pipeline_layout,
        "maxSampledTexturesPerShaderStage": limits.max_sampled_textures_per_shader_stage,
        "maxSamplersPerShaderStage": limits.max_samplers_per_shader_stage,
        "maxStorageBuffersPerShaderStage": limits.max_storage_buffers_per_shader_stage,
        "maxStorageTexturesPerShaderStage": limits.max_storage_textures_per_shader_stage,
        "maxUniformBuffersPerShaderStage": limits.max_uniform_buffers_per_shader_stage,
        "maxUniformBufferBindingSize": limits.max_uniform_buffer_binding_size,
        "maxStorageBufferBindingSize": limits.max_storage_buffer_binding_size,
        "minUniformBufferOffsetAlignment": limits.min_uniform_buffer_offset_alignment,
        "minStorageBufferOffsetAlignment": limits.min_storage_buffer_offset_alignment,
        "maxVertexBuffers": limits.max_vertex_buffers,
        "maxBufferSize": limits.max_buffer_size,
        "maxVertexAttributes": limits.max_vertex_attributes,
        "maxVertexBufferArrayStride": limits.max_vertex_buffer_array_stride,
        "maxInterStageShaderVariables": limits.max_inter_stage_shader_variables,
        "maxColorAttachments": limits.max_color_attachments,
        "maxColorAttachmentBytesPerSample": limits.max_color_attachment_bytes_per_sample,
        "maxComputeWorkgroupStorageSize": limits.max_compute_workgroup_storage_size,
        "maxComputeInvocationsPerWorkgroup": limits.max_compute_invocations_per_workgroup,
        "maxComputeWorkgroupSizeX": limits.max_compute_workgroup_size_x,
        "maxComputeWorkgroupSizeY": limits.max_compute_workgroup_size_y,
        "maxComputeWorkgroupSizeZ": limits.max_compute_workgroup_size_z,
        "maxComputeWorkgroupsPerDimension": limits.max_compute_workgroups_per_dimension,
    })
}

struct Probe {
    on_probe: Function,
    report: Value,
}

impl Probe {
    fn emit(&mut self, stage: &str) -> Result<(), JsValue> {
        self.report["stage"] = json!(stage);
        self.on_probe.call1(
            &JsValue::UNDEFINED,
            &JsValue::from_str(&self.report.to_string()),
        )?;
        Ok(())
    }

    fn blocked(&mut self, reason: &str, message: impl AsRef<str>) -> JsValue {
        let message = message.as_ref();
        self.report["reason"] = json!(reason);
        self.report["message"] = json!(message);
        let _ = self.emit("blocked");
        js_error(message)
    }
}

fn js_error(message: &str) -> JsValue {
    js_sys::Error::new(message).into()
}

struct RenderFailure {
    message: Mutex<Option<String>>,
    on_probe: Function,
}

impl RenderFailure {
    fn message(&self) -> Option<String> {
        self.message.lock().unwrap().clone()
    }

    fn record(&self, reason: &str, message: String) {
        {
            let mut first = self.message.lock().unwrap();
            if first.is_some() {
                return;
            }
            *first = Some(message.clone());
        }
        // A lost surface can stop animation frames before the next draw.
        let event = json!({"stage": "blocked", "reason": reason, "message": message});
        let _ = self
            .on_probe
            .call1(&JsValue::UNDEFINED, &JsValue::from_str(&event.to_string()));
    }
}
