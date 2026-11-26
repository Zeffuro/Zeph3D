use glam::{Mat4, Vec4};

#[repr(C)]
pub(crate) struct Camera {
    projection: [[f32; 4]; 4],
    inverse_projection: [[f32; 4]; 4],
    previous_from_current: [[f32; 4]; 4],
    current_from_previous: [[f32; 4]; 4],
    position: [f32; 4],
    forward: [f32; 4],
    up: [f32; 4],
    right: [f32; 4],
    pub(crate) jitter: [f32; 2],
    pub(crate) near_plane: f32,
    pub(crate) fov: f32,
    pub(crate) reset: u32,
}

impl Camera {
    pub(crate) fn supports(clip: Mat4, eye: [f32; 4]) -> bool {
        let depth = clip.row(2);
        depth.truncate().length_squared() < 1e-8 && depth.w > 0.0 && eye[3] == 0.0
    }

    pub(crate) fn from_clip(
        clip: Mat4,
        previous: Option<Mat4>,
        eye: [f32; 4],
        jitter: [f32; 2],
    ) -> Self {
        let x = clip.row(0).truncate();
        let y = clip.row(1).truncate();
        let forward = clip.row(3).truncate();
        let h = y.length();
        let projection = Mat4::from_cols(
            Vec4::new(x.length(), 0., 0., 0.),
            Vec4::new(0., h, 0., 0.),
            Vec4::new(0., 0., 0., -1.),
            Vec4::new(0., 0., clip.row(2).w, 0.),
        );
        let previous_from_current =
            previous.map_or(Mat4::IDENTITY, |previous| previous * clip.inverse());
        let rows = |matrix: Mat4| matrix.transpose().to_cols_array_2d();
        Self {
            projection: rows(projection),
            inverse_projection: rows(projection.inverse()),
            previous_from_current: rows(previous_from_current),
            current_from_previous: rows(previous_from_current.inverse()),
            position: eye,
            forward: forward.normalize().extend(0.0).to_array(),
            up: y.normalize().extend(0.0).to_array(),
            right: x.normalize().extend(0.0).to_array(),
            jitter,
            near_plane: clip.row(2).w,
            fov: 2.0 * h.recip().atan(),
            reset: u32::from(previous.is_none()),
        }
    }
}
