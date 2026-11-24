use ash::vk;
use zeph_rhi::{MaterialDetailVertex, MaterialUvVertex, Vertex};

pub(crate) const MATERIAL_UV_BINDING: u32 = 2;

pub(crate) fn mesh_bindings() -> [vk::VertexInputBindingDescription; 3] {
    let binding =
        vk::VertexInputBindingDescription::default().input_rate(vk::VertexInputRate::VERTEX);
    [
        binding.binding(0).stride(size_of::<Vertex>() as u32),
        binding
            .binding(1)
            .stride(size_of::<MaterialDetailVertex>() as u32),
        binding
            .binding(MATERIAL_UV_BINDING)
            .stride(size_of::<MaterialUvVertex>() as u32),
    ]
}

pub(crate) fn mesh_attributes() -> [vk::VertexInputAttributeDescription; 13] {
    let material_uv = vk::VertexInputAttributeDescription::default()
        .binding(MATERIAL_UV_BINDING)
        .format(vk::Format::R32G32_SFLOAT);
    [
        vk::VertexInputAttributeDescription::default()
            .location(0)
            .binding(0)
            .format(vk::Format::R32G32B32A32_SFLOAT)
            .offset(std::mem::offset_of!(Vertex, clip_position) as u32),
        vk::VertexInputAttributeDescription::default()
            .location(1)
            .binding(0)
            .format(vk::Format::R32G32B32A32_SFLOAT)
            .offset(std::mem::offset_of!(Vertex, color) as u32),
        vk::VertexInputAttributeDescription::default()
            .location(2)
            .binding(0)
            .format(vk::Format::R32G32_SFLOAT)
            .offset(std::mem::offset_of!(Vertex, uv) as u32),
        vk::VertexInputAttributeDescription::default()
            .location(3)
            .binding(0)
            .format(vk::Format::R32G32B32A32_SFLOAT)
            .offset(std::mem::offset_of!(Vertex, normal_roughness) as u32),
        vk::VertexInputAttributeDescription::default()
            .location(4)
            .binding(0)
            .format(vk::Format::R32G32B32A32_SFLOAT)
            .offset(std::mem::offset_of!(Vertex, view_metallic) as u32),
        vk::VertexInputAttributeDescription::default()
            .location(5)
            .binding(1)
            .format(vk::Format::R32G32B32A32_SFLOAT)
            .offset(std::mem::offset_of!(MaterialDetailVertex, tangent) as u32),
        vk::VertexInputAttributeDescription::default()
            .location(6)
            .binding(1)
            .format(vk::Format::R32G32B32A32_SFLOAT)
            .offset(std::mem::offset_of!(MaterialDetailVertex, emissive_occlusion) as u32),
        vk::VertexInputAttributeDescription::default()
            .location(7)
            .binding(1)
            .format(vk::Format::R32_SFLOAT)
            .offset(std::mem::offset_of!(MaterialDetailVertex, normal_scale) as u32),
        vk::VertexInputAttributeDescription::default()
            .location(8)
            .binding(1)
            .format(vk::Format::R32_SFLOAT)
            .offset(std::mem::offset_of!(MaterialDetailVertex, alpha_cutoff) as u32),
        material_uv
            .location(9)
            .offset(std::mem::offset_of!(MaterialUvVertex, metallic_roughness) as u32),
        material_uv
            .location(10)
            .offset(std::mem::offset_of!(MaterialUvVertex, normal) as u32),
        material_uv
            .location(11)
            .offset(std::mem::offset_of!(MaterialUvVertex, occlusion) as u32),
        material_uv
            .location(12)
            .offset(std::mem::offset_of!(MaterialUvVertex, emissive) as u32),
    ]
}
