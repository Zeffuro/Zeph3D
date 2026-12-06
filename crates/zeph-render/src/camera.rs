use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

use anyhow::{Context, Result, ensure};
use glam::{DVec3, Mat4, Quat, Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use zeph_rhi::Extent;

use crate::{
    CollisionLayer, EntityVisual, Geometry, Project, Projection, Scene, SpriteFacing, ViewStyle,
    geometry, materials,
    skinned::{SkinSample, SkinnedGeometry},
    sprite_facing::world_xy_scale,
};

mod arm;
mod follow;
mod path;
#[cfg(test)]
mod tests;
mod views;
pub(crate) use arm::{
    CameraBlockers, ObstacleBox, ObstacleShape, SceneObstacles, TerrainProbeCache, sweep_obstacles,
};
pub use follow::{CameraCollisionSource, CameraFollow, CameraFollowCollision, CameraOffsetSpace};
pub(crate) use follow::{FollowSample, RigidPose};
pub use path::{CameraInterpolation, CameraKey, CameraPath};
pub use views::CameraMotion;
pub(crate) use views::ShotCamera;
pub use views::{CameraDisplay, CameraPose, CheckpointShotSettings, SceneCamera, SceneCameras};

const NEAR: f32 = 0.1;
const DEFAULT_ORTHOGRAPHIC_FAR: f32 = 24.0;
const MIN_DISTANCE: f32 = 0.125;
const MAX_DISTANCE: f32 = 1.0e12;
const MIN_ORTHOGRAPHIC_HEIGHT: f32 = 0.01;
const MAX_PITCH: f32 = 89.0_f32.to_radians();
const FRAME_OCCUPANCY: f64 = 0.84;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorProjection {
    Perspective,
    Orthographic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorAxisView {
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
}

impl EditorAxisView {
    const ALL: [Self; 6] = [
        Self::Front,
        Self::Back,
        Self::Left,
        Self::Right,
        Self::Top,
        Self::Bottom,
    ];

    fn angles(self) -> (f32, f32) {
        match self {
            Self::Front => (0.0, 0.0),
            Self::Back => (PI, 0.0),
            Self::Left => (3.0 * FRAC_PI_2, 0.0),
            Self::Right => (FRAC_PI_2, 0.0),
            Self::Top => (0.0, -FRAC_PI_2),
            Self::Bottom => (0.0, FRAC_PI_2),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorCamera {
    camera: Camera,
    target: Vec3,
    orthographic_depth: f32,
    perspective_far: Option<f32>,
}

impl EditorCamera {
    pub fn for_scene(scene: &Scene) -> Self {
        Self::for_scene_with_layers(scene, &[])
    }

    pub fn for_scene_with_layers(scene: &Scene, layers: &[CollisionLayer]) -> Self {
        if let Some(camera) = scene
            .play_camera_view()
            .and_then(|view| view.authored_camera_with_layers(scene, layers).ok())
        {
            return camera;
        }
        let camera = Camera::for_scene(scene);
        Self {
            target: camera.target,
            orthographic_depth: camera.framing_radius,
            camera,
            perspective_far: None,
        }
    }

    pub fn supports_scene(scene: &Scene) -> bool {
        !matches!(
            scene.geometry,
            Geometry::Clear { .. }
                | Geometry::Triangle {}
                | Geometry::SpriteTiles(_)
                | Geometry::Physics2d(_)
        )
    }

    pub fn target(self) -> [f32; 3] {
        self.target.to_array()
    }

    pub fn eye(self) -> [f32; 3] {
        self.camera
            .mount
            .map_or_else(|| self.target + self.eye_offset(), |mount| mount.eye)
            .to_array()
    }

    pub fn yaw(self) -> f32 {
        self.camera.yaw
    }

    pub fn pitch(self) -> f32 {
        self.camera.pitch
    }

    pub fn rotation(self) -> Quat {
        self.orientation()
    }

    /// Camera corners in bottom-left, bottom-right, top-right, top-left order.
    pub fn guide_corners(self, extent: Extent, depth: f32) -> Result<[[f32; 3]; 4]> {
        ensure!(
            depth > 0.0 && depth <= MAX_DISTANCE,
            "camera guide depth must be positive and within the supported range"
        );
        let (_, vertical) = self.camera.tangents(extent)?;
        let half_height = match self.projection() {
            EditorProjection::Perspective => depth * vertical,
            EditorProjection::Orthographic => self.camera.orthographic_half_height(vertical),
        };
        let half_width = half_height * (extent.width as f32 / extent.height as f32);
        let eye = Vec3::from_array(self.eye());
        let rotation = self.rotation();
        Ok(
            [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]].map(|[x, y]| {
                (eye + rotation * Vec3::new(x * half_width, y * half_height, -depth)).to_array()
            }),
        )
    }

    pub fn distance(self) -> f32 {
        self.camera.distance
    }

    pub fn projection(self) -> EditorProjection {
        match self.camera.projection {
            Projection::Perspective => EditorProjection::Perspective,
            Projection::Isometric | Projection::Orthographic => EditorProjection::Orthographic,
        }
    }

    pub fn with_perspective_far(mut self, far: f32) -> Result<Self> {
        ensure!(
            self.projection() == EditorProjection::Perspective && far.is_finite() && far > NEAR,
            "perspective far plane must be finite and greater than {NEAR}"
        );
        self.perspective_far = Some(far);
        Ok(self)
    }

    pub fn orbit(&mut self, yaw: f32, pitch: f32) -> Result<()> {
        ensure!(
            yaw.is_finite() && pitch.is_finite(),
            "camera angles must be finite"
        );
        if yaw != 0.0 || pitch != 0.0 {
            self.camera.mount = None;
        }
        if yaw != 0.0 {
            self.camera.yaw = (self.camera.yaw + yaw).rem_euclid(TAU);
        }
        if pitch != 0.0 {
            self.camera.pitch = (self.camera.pitch + pitch).clamp(-MAX_PITCH, MAX_PITCH);
        }
        Ok(())
    }

    /// Pixel deltas move the picture with the pointer at the target depth.
    pub fn pan(&mut self, delta: [f32; 2], extent: Extent) -> Result<()> {
        ensure!(
            delta.iter().all(|value| value.is_finite()),
            "camera pan must be finite"
        );
        let (_, vertical) = self.camera.tangents(extent)?;
        let height = match self.projection() {
            EditorProjection::Perspective => 2.0 * self.distance() * vertical,
            EditorProjection::Orthographic => 2.0 * self.camera.orthographic_half_height(vertical),
        };
        let units_per_pixel = height / extent.height as f32;
        let [x, y] = delta;
        let mut next = *self;
        next.camera.mount = None;
        next.target += self.orientation() * (Vec3::new(-x, y, 0.0) * units_per_pixel);
        self.update(next)
    }

    /// Positive steps move closer to the target or reduce the orthographic span.
    pub fn dolly(&mut self, steps: f32) -> Result<()> {
        ensure!(steps.is_finite(), "camera dolly must be finite");
        let scale = (-f64::from(steps) * 0.18).clamp(-40.0, 40.0).exp();
        let mut next = *self;
        next.camera.mount = None;
        next.camera.distance = (f64::from(self.distance()) * scale)
            .clamp(f64::from(MIN_DISTANCE), f64::from(MAX_DISTANCE))
            as f32;
        if self.projection() == EditorProjection::Orthographic
            && let Some(height) = &mut next.camera.orthographic_height
        {
            *height = (f64::from(*height) * scale)
                .clamp(f64::from(MIN_ORTHOGRAPHIC_HEIGHT), f64::from(MAX_DISTANCE))
                as f32;
        }
        self.update(next)
    }

    /// Rotate about the eye, then move in camera-local right, up and forward units.
    pub fn fly(&mut self, look: [f32; 2], movement: [f32; 3]) -> Result<()> {
        ensure!(
            movement.iter().all(|value| value.is_finite()),
            "camera flight must be finite"
        );
        let mut next = *self;
        next.orbit(look[0], look[1])?;
        next.camera.mount = None;
        let [x, y, z] = movement;
        next.target +=
            self.eye_offset() - next.eye_offset() + next.orientation() * Vec3::new(x, y, -z);
        self.update(next)
    }

    pub fn set_projection(&mut self, projection: EditorProjection) -> Result<()> {
        let mut next = *self;
        next.camera.mount = None;
        next.camera.projection = match projection {
            EditorProjection::Perspective => Projection::Perspective,
            EditorProjection::Orthographic => Projection::Isometric,
        };
        self.update(next)
    }

    pub fn center_on_origin(&mut self) {
        self.target = Vec3::ZERO;
        self.camera.mount = None;
    }

    pub fn set_axis_view(&mut self, view: EditorAxisView) {
        (self.camera.yaw, self.camera.pitch) = view.angles();
        self.camera.mount = None;
        self.camera.roll = 0.0;
        self.camera.projection = Projection::Isometric;
    }

    pub fn axis_view(self) -> Option<EditorAxisView> {
        if self.projection() != EditorProjection::Orthographic || self.camera.roll != 0.0 {
            return None;
        }
        EditorAxisView::ALL
            .into_iter()
            .find(|view| view.angles() == (self.yaw(), self.pitch()))
    }

    pub fn frame_selection(
        &mut self,
        project: &Project,
        scene: usize,
        ids: &[String],
        extent: Extent,
    ) -> Result<()> {
        self.frame_bounds(selection_bounds(project, scene, ids)?, extent)
    }

    pub fn frame_terrain(
        &mut self,
        terrain: &crate::TerrainSettings,
        extent: Extent,
    ) -> Result<()> {
        terrain.validate_geometry()?;
        let (min, max) = terrain.bounds();
        let mut next = *self;
        next.camera.pitch = next.camera.pitch.min(-0.65);
        next.camera.roll = 0.0;
        next.frame_bounds(
            Bounds {
                min: min.as_dvec3(),
                max: max.as_dvec3(),
            },
            extent,
        )?;
        *self = next;
        Ok(())
    }

    fn frame_bounds(&mut self, bounds: Bounds, extent: Extent) -> Result<()> {
        let (tan_x, tan_y) = self.camera.tangents(extent)?;
        let mut next = *self;
        next.camera.mount = None;
        next.target = ((bounds.min + bounds.max) * 0.5).as_vec3();
        let inverse = self.orientation().as_dquat().conjugate();
        // The extracted clip matrix uses f32 even when the bounds are far from the origin.
        let precision =
            (next.target.abs().max_element() as f64 * f64::from(f32::EPSILON) * 8.0).max(1.0e-3);
        let mut radius = 0.0_f64;
        let mut distance = f64::from(MIN_DISTANCE);
        for corner in corners(bounds.min, bounds.max) {
            let offset = corner - next.target.as_dvec3();
            radius = radius.max(offset.length());
            let DVec3 { x, y, z } = inverse * offset;
            let lateral = ((x.abs() + precision) / f64::from(tan_x))
                .max((y.abs() + precision) / f64::from(tan_y))
                / FRAME_OCCUPANCY;
            distance = distance
                .max(lateral)
                .max(z + lateral + precision)
                .max(z + f64::from(NEAR) + precision);
        }
        next.camera.distance = distance as f32;
        if self.projection() == EditorProjection::Orthographic
            && let Some(height) = &mut next.camera.orthographic_height
        {
            *height =
                (2.0 * next.camera.distance * tan_y).clamp(MIN_ORTHOGRAPHIC_HEIGHT, MAX_DISTANCE);
        }
        next.orthographic_depth = (radius + f64::from(2.0 * NEAR) + precision) as f32;
        self.update(next)
    }

    fn update(&mut self, next: Self) -> Result<()> {
        ensure!(
            (MIN_DISTANCE..=MAX_DISTANCE).contains(&next.distance())
                && next.target.abs().max_element() <= MAX_DISTANCE
                && next.target.is_finite()
                && next.orthographic_depth <= MAX_DISTANCE,
            "camera would exceed the supported coordinate range"
        );
        *self = next;
        Ok(())
    }

    fn eye_distance(self) -> f32 {
        match self.projection() {
            EditorProjection::Perspective => self.distance(),
            EditorProjection::Orthographic => self.distance().max(self.orthographic_depth),
        }
    }

    fn eye_offset(self) -> Vec3 {
        self.orientation() * Vec3::Z * self.eye_distance()
    }

    pub(super) fn orientation(&self) -> Quat {
        self.camera.orientation()
    }

    pub(super) fn view(&self, extent: Extent, style: ViewStyle) -> materials::View {
        let eye_distance = self.eye_distance();
        let far = DEFAULT_ORTHOGRAPHIC_FAR
            .max(eye_distance + self.orthographic_depth.max(eye_distance * 0.25));
        let mut view = self
            .camera
            .view_at(extent, style, self.target, eye_distance, far, true);
        if let Some(far) = self.perspective_far.filter(|_| !view.orthographic) {
            // Convert infinite reverse Z to finite reverse Z without changing the lens.
            let ratio = NEAR / (far - NEAR);
            let mut columns = view.clip.to_cols_array_2d();
            for col in &mut columns {
                col[2] = (1.0 + ratio) * col[2] - ratio * col[3];
            }
            view.clip = Mat4::from_cols_array_2d(&columns);
        }
        view
    }

    pub(crate) fn return_to_follow(
        mut self,
        rig: &zeph_gameplay::character::CameraRig,
        phase: f32,
        aspect: f32,
    ) -> Self {
        let follow = Camera {
            yaw: -rig.yaw(),
            pitch: -rig.pitch(),
            roll: 0.0,
            fov_y_degrees: None,
            mount: None,
            ..self.camera
        };
        let distance = rig.distance().max(0.0001);
        let follow_eye = rig.target() + follow.orientation() * Vec3::Z * distance;
        let eye = Vec3::from_array(self.eye()).lerp(follow_eye, phase);
        let rotation = self
            .orientation()
            .slerp(follow.orientation(), phase)
            .normalize();
        self.camera.distance += (distance - self.camera.distance) * phase;
        self.camera.fov_y_degrees = self.camera.fov_y_degrees.map(|start| {
            let end = (2.0 * follow.vertical_tangent(aspect).atan()).to_degrees();
            start + (end - start) * phase
        });
        self.camera.mount = Some(Mount { eye, rotation });
        self.target = eye - self.eye_offset();
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Camera {
    pub(super) yaw: f32,
    pub(super) pitch: f32,
    roll: f32,
    pub(super) distance: f32,
    pub(super) projection: Projection,
    target: Vec3,
    framing_radius: f32,
    fov_y_degrees: Option<f32>,
    orthographic_height: Option<f32>,
    mount: Option<Mount>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Mount {
    eye: Vec3,
    rotation: Quat,
}

impl Camera {
    pub(super) fn for_scene(scene: &Scene) -> Self {
        let projection = scene.projection;
        let (yaw, pitch) = match projection {
            Projection::Perspective | Projection::Orthographic => (0.0, 0.0),
            Projection::Isometric => (FRAC_PI_4, -(1.0 / 3.0_f32.sqrt()).asin()),
        };
        let mut camera = Self {
            yaw,
            pitch,
            roll: 0.0,
            distance: 4.7,
            projection,
            target: Vec3::ZERO,
            framing_radius: 0.0,
            fov_y_degrees: None,
            orthographic_height: None,
            mount: None,
        };
        if projection == Projection::Orthographic {
            return camera;
        }
        match scene.geometry {
            Geometry::Entities(ref entities) if let Some(duel) = &entities.duel => {
                camera.distance = duel.stage_half_width() * 1.8;
                camera.yaw = 0.0;
                camera.pitch = 0.0;
                camera.projection = Projection::Isometric;
            }
            Geometry::Entities(ref entities)
                if entities
                    .navigation
                    .as_ref()
                    .is_some_and(|board| board.bake.is_none()) =>
            {
                camera.distance = 6.0;
                camera.yaw = 0.0;
                camera.pitch = -1.32;
            }
            Geometry::Entities(ref entities) if let Some(terrain) = &entities.terrain => {
                (camera.target, camera.framing_radius) = terrain.center_and_radius();
                camera.distance = (camera.framing_radius * 2.75).max(4.7);
                camera.yaw = 0.42;
                camera.pitch = -0.75;
            }
            Geometry::Entities(ref entities) if entities.character.is_some() => {
                camera.distance = 15.0;
                camera.yaw = 0.62;
                camera.pitch = -0.62;
            }
            Geometry::InputWorkshop {} => camera.distance = 6.2,
            Geometry::Physics3d(_) => camera.distance = 7.2,
            Geometry::VisibilityGrid {} => camera.distance = 6.4,
            Geometry::MeshVisibility(ref grid) => {
                camera.distance = (f32::from(grid.side) * 0.90).clamp(4.7, 12.0);
                if projection == Projection::Perspective {
                    camera.yaw = 0.63;
                    camera.pitch = -0.46;
                }
            }
            Geometry::HdrLighting(_) => {
                camera.distance = 7.8;
                camera.yaw = 0.58;
                camera.pitch = -0.58;
            }
            Geometry::GameplayReload {} => {
                if projection == Projection::Perspective {
                    camera.yaw = 0.14;
                    camera.pitch = -0.22;
                }
                camera.distance = 5.2;
            }
            _ => {}
        }
        camera
    }

    pub(super) fn orientation(&self) -> Quat {
        if let Some(mount) = self.mount {
            return mount.rotation;
        }
        let orientation = Quat::from_rotation_y(self.yaw) * Quat::from_rotation_x(self.pitch);
        if self.roll == 0.0 {
            orientation
        } else {
            orientation * Quat::from_rotation_z(self.roll)
        }
    }

    pub(super) fn projection(&self, extent: Extent, style: ViewStyle) -> materials::View {
        let far = if self.framing_radius > 0.0 {
            DEFAULT_ORTHOGRAPHIC_FAR.max(self.distance + self.framing_radius + 2.0 * NEAR)
        } else {
            DEFAULT_ORTHOGRAPHIC_FAR
        };
        self.view_at(
            extent,
            style,
            self.target,
            self.distance,
            far,
            self.framing_radius > 0.0,
        )
    }

    pub(super) fn follow(
        &self,
        extent: Extent,
        style: ViewStyle,
        rig: &zeph_gameplay::character::CameraRig,
    ) -> materials::View {
        let mut camera = Self {
            yaw: -rig.yaw(),
            pitch: -rig.pitch(),
            distance: rig.config().distance,
            ..*self
        };
        if rig.config().look.perspective == crate::CameraPerspective::FirstPerson {
            camera.projection = Projection::Perspective;
            camera.mount = Some(Mount {
                eye: rig.eye(),
                rotation: camera.orientation(),
            });
        }
        camera.view_at(
            extent,
            style,
            rig.target(),
            rig.distance().max(0.0001),
            DEFAULT_ORTHOGRAPHIC_FAR,
            true,
        )
    }

    pub(super) fn board(
        &self,
        extent: Extent,
        style: ViewStyle,
        bounds: [[f32; 2]; 2],
    ) -> materials::View {
        let [min, max] = bounds.map(glam::Vec2::from_array);
        let center = min + (max - min) * 0.5;
        let half = (max - min) * 0.5;
        let aspect = extent.width as f32 / extent.height as f32;
        let orbit = self.yaw.sin().abs().max(0.0);
        let half_width = half.x + orbit * half.y;
        let half_height = half.y + orbit * half.x;
        let fit = half_height.max(half_width / aspect) * 1.17;
        let zoom = self.distance / 6.0;
        let lens = fit * zoom * aspect.min(1.0) / 0.40_f32.tan();
        let camera = Self {
            distance: lens,
            ..*self
        };
        let eye_distance = lens.max(half.length() * 1.2 + 5.0);
        camera.view_at(
            extent,
            style,
            Vec3::new(center.x, 0.0, center.y),
            eye_distance,
            eye_distance + half.length() * 2.0 + 8.0,
            true,
        )
    }

    pub(super) fn duel(
        &self,
        extent: Extent,
        style: ViewStyle,
        center: f32,
        stage_half_width: f32,
        height: f32,
    ) -> materials::View {
        let aspect = extent.width as f32 / extent.height as f32;
        let span = (stage_half_width * 1.15 / aspect).max(height * 1.2);
        let camera = Self {
            yaw: 0.0,
            pitch: 0.0,
            distance: span * aspect.min(1.0) / 0.40_f32.tan(),
            projection: Projection::Isometric,
            ..*self
        };
        camera.view_at(
            extent,
            style,
            Vec3::new(center, height * 0.72, 0.0),
            12.0,
            DEFAULT_ORTHOGRAPHIC_FAR,
            true,
        )
    }

    fn view_at(
        &self,
        extent: Extent,
        style: ViewStyle,
        target: Vec3,
        eye_distance: f32,
        far: f32,
        stable_narrow_aspect: bool,
    ) -> materials::View {
        let aspect = extent.width as f32 / extent.height as f32;
        let tan_half_fov = self.vertical_tangent(aspect);
        let fov = 2.0 * tan_half_fov.atan();
        let orientation = self.orientation();
        let back = orientation * Vec3::Z;
        let up = if self.mount.is_some() || self.roll != 0.0 || self.pitch.abs() == FRAC_PI_2 {
            // World up is parallel to the viewing direction at the poles.
            orientation * Vec3::Y
        } else {
            Vec3::Y
        };
        let offset = back * eye_distance;
        let (eye, view) = if let Some(mount) = self.mount {
            (mount.eye, Mat4::look_to_rh(mount.eye, -back, up))
        } else if target == Vec3::ZERO {
            (offset, Mat4::look_at_rh(offset, Vec3::ZERO, up))
        } else {
            let eye = target + offset;
            (eye, Mat4::look_to_rh(eye, -back, up))
        };
        // Form the lens directly when the half FOV would round too close to pi / 2.
        let narrow = stable_narrow_aspect && aspect < 0.01;
        let orthographic = self.projection != Projection::Perspective;
        let projection = match self.projection {
            Projection::Perspective if narrow => Mat4::from_cols(
                Vec4::new((tan_half_fov * aspect).recip(), 0.0, 0.0, 0.0),
                Vec4::new(0.0, tan_half_fov.recip(), 0.0, 0.0),
                Vec4::new(0.0, 0.0, 0.0, -1.0),
                Vec4::new(0.0, 0.0, NEAR, 0.0),
            ),
            Projection::Perspective => Mat4::perspective_infinite_reverse_rh(fov, aspect, NEAR),
            Projection::Isometric | Projection::Orthographic => {
                let tangent = if narrow {
                    tan_half_fov
                } else {
                    (fov * 0.5).tan()
                };
                let half_height = self.orthographic_half_height(tangent);
                let half_width = half_height * aspect;
                Mat4::orthographic_rh(
                    -half_width,
                    half_width,
                    -half_height,
                    half_height,
                    far,
                    NEAR,
                )
            }
        };
        materials::View {
            clip: projection * view,
            eye: if orthographic { offset } else { eye },
            view_depth: -view.row(2),
            level_back: if self.mount.is_some() {
                horizontal_unit(back)
                    .unwrap_or_else(|| (orientation * Vec3::X).cross(Vec3::Y).normalize())
            } else {
                let (sine, cosine) = self.yaw.sin_cos();
                Vec3::new(sine, 0.0, cosine)
            },
            style,
            orthographic,
        }
    }

    fn tangents(&self, extent: Extent) -> Result<(f32, f32)> {
        ensure!(extent.has_area(), "camera requires a nonempty viewport");
        let aspect = extent.width as f32 / extent.height as f32;
        let vertical = self.vertical_tangent(aspect);
        Ok((vertical * aspect, vertical))
    }

    fn vertical_tangent(&self, aspect: f32) -> f32 {
        self.fov_y_degrees.map_or_else(
            || 0.40_f32.tan() / aspect.min(1.0),
            |fov| (0.5 * fov.to_radians()).tan(),
        )
    }

    fn orthographic_half_height(&self, tangent: f32) -> f32 {
        self.orthographic_height
            .map_or(self.distance * tangent, |height| height * 0.5)
    }
}

pub(super) fn horizontal_unit(direction: Vec3) -> Option<Vec3> {
    const POLE_TOLERANCE: f32 = 4.0 * f32::EPSILON;
    let flat = direction.with_y(0.0);
    (flat.length_squared() > POLE_TOLERANCE * POLE_TOLERANCE).then(|| flat.normalize())
}

struct Bounds {
    min: DVec3,
    max: DVec3,
}

impl Bounds {
    fn include(&mut self, model: Mat4, position: Vec3) -> Result<()> {
        let point = model.transform_point3(position).as_dvec3();
        ensure!(
            point.is_finite(),
            "selected geometry has a non-finite position"
        );
        self.min = self.min.min(point);
        self.max = self.max.max(point);
        Ok(())
    }
}

fn selection_bounds(project: &Project, scene: usize, ids: &[String]) -> Result<Bounds> {
    let definition = project
        .scenes
        .get(scene)
        .context("scene index outside project")?;
    let scene = definition
        .entities()
        .context("scene has no authored entities")?;
    let mut bounds = Bounds {
        min: DVec3::splat(f64::INFINITY),
        max: DVec3::splat(f64::NEG_INFINITY),
    };
    let mut skin_geometry = SkinnedGeometry::default();
    scene.visit_selected_visuals(ids, |visual, world| {
        match visual {
            EntityVisual::Cube => {
                for position in geometry::CUBE_CORNERS {
                    bounds.include(world, Vec3::from_array(position))?;
                }
            }
            EntityVisual::Sprite { size, facing, .. } if !facing.is_fixed() => {
                let center = world.w_axis.truncate();
                let half_size = Vec2::from_array(*size) * world_xy_scale(world) * 0.5;
                let half_bounds = if *facing == SpriteFacing::FaceCameraUpright {
                    Vec3::new(half_size.x, half_size.y, half_size.x)
                } else {
                    Vec3::splat(half_size.length())
                };
                bounds.include(Mat4::IDENTITY, center - half_bounds)?;
                bounds.include(Mat4::IDENTITY, center + half_bounds)?;
            }
            EntityVisual::Sprite { size, .. } => {
                for [x, y] in [[-1.0, -1.0], [-1.0, 1.0], [1.0, -1.0], [1.0, 1.0]] {
                    bounds.include(world, Vec3::new(x * size[0] * 0.5, y * size[1] * 0.5, 0.0))?;
                }
            }
            EntityVisual::Mesh { asset, .. } => {
                let mesh = project
                    .mesh_ids
                    .get(asset)
                    .and_then(|&index| project.meshes.get(index as usize))
                    .with_context(|| format!("missing cooked mesh {asset}"))?;
                let (center, scale) = if definition.source_mesh_coordinates {
                    (Vec3::ZERO, 1.0)
                } else {
                    materials::mesh_normalization(mesh)
                };
                for primitive in mesh.primitives() {
                    for &index in &primitive.indices {
                        let position =
                            Vec3::from_array(primitive.vertices[index as usize].position);
                        bounds.include(world, (position - center) * scale)?;
                    }
                }
            }
            EntityVisual::Skinned {
                asset, playback, ..
            } => {
                let skin = project
                    .animation_asset(asset)
                    .with_context(|| format!("missing cooked animation {asset}"))?;
                let (vertices, _) =
                    skin_geometry.sample(skin, SkinSample::Playback(*playback, 0.0), false)?;
                for &index in skin.indices() {
                    bounds.include(world, Vec3::from_array(vertices[index as usize].position))?;
                }
            }
        }
        Ok(())
    })?;
    ensure!(
        bounds.min.is_finite(),
        "selection has no authored visual bounds"
    );
    Ok(bounds)
}

fn corners(min: DVec3, max: DVec3) -> [DVec3; 8] {
    geometry::CUBE_CORNERS.map(|point| {
        DVec3::from_array(std::array::from_fn(|axis| {
            if point[axis] < 0.0 {
                min[axis]
            } else {
                max[axis]
            }
        }))
    })
}
