#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointFrame<V, R> {
    pub anchor: V,
    pub orientation: R,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FixedDesc<V, R> {
    pub local_frames: [JointFrame<V, R>; 2],
    pub contacts_enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderDesc<V, R> {
    pub local_frames: [JointFrame<V, R>; 2],
    /// Translation along the first frame's local X axis.
    pub limits: Option<[f32; 2]>,
    pub contacts_enabled: bool,
}

pub type JointFrame2d = JointFrame<glam::Vec2, f32>;
pub type JointFrame3d = JointFrame<glam::Vec3, glam::Quat>;
pub type FixedDesc2d = FixedDesc<glam::Vec2, f32>;
pub type FixedDesc3d = FixedDesc<glam::Vec3, glam::Quat>;
pub type SliderDesc2d = SliderDesc<glam::Vec2, f32>;
pub type SliderDesc3d = SliderDesc<glam::Vec3, glam::Quat>;
