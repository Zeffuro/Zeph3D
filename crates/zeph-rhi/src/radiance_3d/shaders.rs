pub const CACHE_SHADER: &str = concat!(
    include_str!("../../shaders/lighting/radiance_3d/cache.wgsl"),
    include_str!("../../shaders/lighting/radiance_3d/traversal.wgsl"),
    include_str!("../../shaders/lighting/radiance_3d/pack.wgsl"),
);
pub const RECONSTRUCT_SHADER: &str =
    include_str!("../../shaders/lighting/radiance_3d/reconstruct.wgsl");
pub const TRAVERSAL_SHADER: &str =
    include_str!("../../shaders/lighting/radiance_3d/traversal.wgsl");
pub const SCATTER_SHADER: &str = include_str!("../../shaders/lighting/radiance_3d/scatter.wgsl");
