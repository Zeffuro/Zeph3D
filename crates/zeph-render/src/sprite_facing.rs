use glam::{Mat4, Quat, Vec2, Vec3};
use zeph_scene::{DrawInstance, Runtime};

use crate::{EntityScene, SpriteFacing, camera::horizontal_unit, materials::View};

#[derive(Clone, Copy)]
pub(crate) struct SpritePlacement {
    size: [f32; 2],
    facing: SpriteFacing,
    flip: Vec2,
    roll: f32,
}

impl SpritePlacement {
    pub(crate) fn new(
        size: [f32; 2],
        facing: SpriteFacing,
        scene: &EntityScene,
        index: usize,
        parents: &[Option<usize>],
    ) -> Self {
        let mut flip = Vec2::ONE;
        if !facing.is_fixed() {
            // Inherit authored XY flips independently of the rotations the card replaces.
            let mut ancestor = Some(index);
            while let Some(node) = ancestor {
                let [x, y, _] = scene.entities[node].transform.scale;
                flip *= Vec2::new(x.signum(), y.signum());
                ancestor = parents[node];
            }
        }
        Self {
            size,
            facing,
            flip,
            roll: scene.entities[index].transform.rotation_degrees[2].to_radians(),
        }
    }

    pub(super) fn clip(self, instance: &DrawInstance, camera: View, runtime: &Runtime) -> Mat4 {
        let [width, height] = self.size;
        let delta = if self.facing == SpriteFacing::FaceCamera {
            runtime
                .extracted_local_rotation_delta(instance.entity)
                .unwrap_or_default()
        } else {
            Quat::IDENTITY
        };
        camera.clip
            * self.model(instance.transform, camera, delta)
            * Mat4::from_scale(Vec3::new(width * 0.5, height * 0.5, 1.0))
    }

    fn model(self, world: Mat4, camera: View, delta: Quat) -> Mat4 {
        if self.facing.is_fixed() {
            return world;
        }
        let center = world.w_axis.truncate();
        let camera_back = -camera.view_depth.truncate();
        let back = if camera.orthographic {
            camera_back
        } else {
            (camera.eye - center).try_normalize().unwrap_or(camera_back)
        };
        let (right, up, back) = match self.facing {
            SpriteFacing::FaceCamera => {
                let camera_right = camera.clip.row(0).truncate().normalize();
                let camera_up = camera_back.cross(camera_right);
                let right = camera_up
                    .cross(back)
                    .try_normalize()
                    .unwrap_or_else(|| camera_right.reject_from_normalized(back).normalize());
                let up = back.cross(right);
                let (sine, cosine) = roll_sine_cosine(self.roll, delta);
                (cosine * right + sine * up, cosine * up - sine * right, back)
            }
            SpriteFacing::FaceCameraUpright => {
                let back = if camera.orthographic {
                    camera.level_back
                } else {
                    horizontal_unit(back).unwrap_or(camera.level_back)
                };
                (Vec3::Y.cross(back), Vec3::Y, back)
            }
            SpriteFacing::Fixed => unreachable!(),
        };
        let scale = self.flip * world_xy_scale(world);
        Mat4::from_cols(
            (right * scale.x).extend(0.0),
            (up * scale.y).extend(0.0),
            back.extend(0.0),
            world.w_axis,
        )
    }
}

pub(super) fn world_xy_scale(world: Mat4) -> Vec2 {
    Vec2::new(
        world.x_axis.truncate().length(),
        world.y_axis.truncate().length(),
    )
}

fn roll_sine_cosine(roll: f32, delta: Quat) -> (f32, f32) {
    let (sine, cosine) = roll.sin_cos();
    // The local Z twist is the normalized Z/W projection of the post-authored rotation.
    let squared = delta.z * delta.z + delta.w * delta.w;
    if squared <= f32::EPSILON * f32::EPSILON {
        return (sine, cosine);
    }
    let turn_sine = 2.0 * delta.z * delta.w / squared;
    let turn_cosine = (delta.w * delta.w - delta.z * delta.z) / squared;
    (
        sine * turn_cosine + cosine * turn_sine,
        cosine * turn_cosine - sine * turn_sine,
    )
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use anyhow::Result;
    use serde_json::json;
    use zeph_rhi::Extent;

    use crate::{CameraPose, EditorCamera, EditorProjection, EntityVisual, ViewStyle};

    use super::*;

    fn camera(target: Vec3, pitch: f32, roll: f32, projection: EditorProjection) -> Result<View> {
        Ok(EditorCamera::from_pose(CameraPose {
            target: target.to_array(),
            yaw: 0.7,
            pitch,
            roll,
            distance: 5.0,
            projection,
            orthographic_depth: 0.0,
            fov_y_degrees: Some(51.0),
            orthographic_height: None,
        })?
        .view(
            Extent {
                width: 640,
                height: 480,
            },
            ViewStyle::Standard,
        ))
    }

    fn placement(facing: SpriteFacing, roll: f32) -> SpritePlacement {
        SpritePlacement {
            size: [2.0, 3.0],
            facing,
            flip: Vec2::ONE,
            roll,
        }
    }

    #[test]
    fn sprite_facing_round_trips_without_rewriting_legacy_fixed_visuals() -> Result<()> {
        let legacy = json!({"type":"sprite", "texture":"texture/checker", "size":[2.0,3.0]});
        let visual: EntityVisual = serde_json::from_value(legacy.clone())?;
        assert!(matches!(
            visual,
            EntityVisual::Sprite {
                facing: SpriteFacing::Fixed,
                ..
            }
        ));
        assert_eq!(serde_json::to_value(visual)?, legacy);
        for value in ["fixed", "face_camera", "face_camera_upright"] {
            let mut authored = legacy.clone();
            authored["facing"] = json!(value);
            let visual: EntityVisual = serde_json::from_value(authored.clone())?;
            assert_eq!(
                serde_json::to_value(visual)?,
                if value == "fixed" {
                    legacy.clone()
                } else {
                    authored
                }
            );
        }
        let mut invalid = legacy;
        invalid["facing"] = json!("face_something_else");
        assert!(serde_json::from_value::<EntityVisual>(invalid).is_err());
        Ok(())
    }

    #[test]
    fn sprite_facing_uses_the_perspective_eye_and_parallel_orthographic_direction() -> Result<()> {
        let card = placement(SpriteFacing::FaceCamera, 0.3);
        let perspective = camera(Vec3::ZERO, -0.5, 0.4, EditorProjection::Perspective)?;
        let world = Mat4::from_translation(Vec3::new(-1.0, 0.7, 1.0));
        let model = card.model(world, perspective, Quat::IDENTITY);
        let center = world.w_axis.truncate();
        let back = (perspective.eye - center).normalize();
        assert!(model.z_axis.truncate().abs_diff_eq(back, 1e-6));
        assert!(
            !model
                .z_axis
                .truncate()
                .abs_diff_eq(-perspective.view_depth.truncate(), 1e-2)
        );
        let camera_back = -perspective.view_depth.truncate();
        let camera_right = perspective.clip.row(0).truncate().normalize();
        let right = camera_back.cross(camera_right).cross(back).normalize();
        let up = back.cross(right);
        let rolled = model.x_axis.truncate();
        assert!((rolled.dot(up) - card.roll.sin()).abs() < 1e-6);
        assert!((rolled.dot(right) - card.roll.cos()).abs() < 1e-6);
        assert_eq!(model.w_axis, world.w_axis);

        let orthographic = camera(Vec3::ONE, -0.5, 0.4, EditorProjection::Orthographic)?;
        let first = card.model(world, orthographic, Quat::IDENTITY);
        let second = card.model(Mat4::IDENTITY, orthographic, Quat::IDENTITY);
        assert_eq!(first.x_axis, second.x_axis);
        assert_eq!(first.y_axis, second.y_axis);
        assert_eq!(first.z_axis, second.z_axis);
        assert!(
            first
                .z_axis
                .truncate()
                .abs_diff_eq(-orthographic.view_depth.truncate(), 1e-6)
        );
        let at_eye = card.model(
            Mat4::from_translation(perspective.eye),
            perspective,
            Quat::IDENTITY,
        );
        assert!(at_eye.is_finite());
        assert!(at_eye.z_axis.truncate().abs_diff_eq(camera_back, 1e-6));
        Ok(())
    }

    #[test]
    fn sprite_facing_preserves_only_the_sampled_local_z_twist() {
        let roll = 0.4_f32;
        for heading in [
            Quat::from_rotation_y(1.0),
            Quat::from_rotation_x(std::f32::consts::PI),
        ] {
            let (sine, cosine) = roll_sine_cosine(roll, heading);
            assert!((sine - roll.sin()).abs() < 1e-6);
            assert!((cosine - roll.cos()).abs() < 1e-6);
        }
        let turn = -0.75;
        let delta = Quat::from_rotation_x(1.0) * Quat::from_rotation_z(turn);
        let (sine, cosine) = roll_sine_cosine(roll, delta);
        assert!((sine - (roll + turn).sin()).abs() < 1e-6);
        assert!((cosine - (roll + turn).cos()).abs() < 1e-6);
    }

    #[test]
    fn sprite_facing_upright_keeps_world_y_and_handles_overhead_views() -> Result<()> {
        let card = placement(SpriteFacing::FaceCameraUpright, 1.1);
        let twist = Quat::from_rotation_z(1.2);
        let level = Quat::from_rotation_y(0.7) * Vec3::Z;
        for projection in [
            EditorProjection::Perspective,
            EditorProjection::Orthographic,
        ] {
            let tilted = camera(Vec3::ZERO, -0.55, 0.4, projection)?;
            let model = card.model(Mat4::IDENTITY, tilted, twist);
            assert_eq!(model.y_axis.truncate(), Vec3::Y);
            assert!(model.z_axis.truncate().abs_diff_eq(level, 1e-6));

            for pole in [-FRAC_PI_2, FRAC_PI_2] {
                let overhead = camera(Vec3::ZERO, pole, 0.4, projection)?;
                let model = card.model(Mat4::IDENTITY, overhead, twist);
                assert!(model.is_finite());
                assert_eq!(model.y_axis.truncate(), Vec3::Y);
                assert!(model.z_axis.truncate().abs_diff_eq(level, 1e-6));
                let near = camera(Vec3::ZERO, pole - pole.signum() * 5e-5, 0.4, projection)?;
                assert!(model.abs_diff_eq(card.model(Mat4::IDENTITY, near, twist), 0.005));
                if projection == EditorProjection::Perspective {
                    // This view has a resolvable XZ direction smaller than the former cutoff.
                    let near_pole =
                        Mat4::from_translation(overhead.eye - Vec3::new(0.00002, 5.0, 0.0));
                    let offset = card.model(near_pole, overhead, twist);
                    assert!(offset.z_axis.truncate().abs_diff_eq(Vec3::X, 1e-6));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn sprite_facing_inherits_dimensions_and_authored_xy_reflections() -> Result<()> {
        let scene: EntityScene = serde_json::from_value(json!({"entities":[
            {"id":"parent","name":"Parent","transform":{
                "translation":[3,2,1],"rotation_degrees":[13,-24,36],"scale":[-2,3,-4]}},
            {"id":"child","name":"Child","parent":"parent","transform":{
                "translation":[0.5,0.6,0.7],"rotation_degrees":[17,34,51],"scale":[1,-2,3]}}
        ]}))?;
        let (_, parents) = scene.layout()?;
        let world = scene.world_transforms("child")?.unwrap().world;
        let view = camera(
            world.w_axis.truncate(),
            -0.4,
            0.2,
            EditorProjection::Perspective,
        )?;
        let upright = SpritePlacement::new(
            [2.0, 1.0],
            SpriteFacing::FaceCameraUpright,
            &scene,
            1,
            &parents,
        );
        let billboard = upright.model(world, view, Quat::IDENTITY);
        let back = horizontal_unit(view.eye - world.w_axis.truncate()).unwrap();
        let lengths = world_xy_scale(world);
        assert!(
            billboard
                .x_axis
                .truncate()
                .abs_diff_eq(-Vec3::Y.cross(back) * lengths.x, 1e-6)
        );
        assert_eq!(billboard.y_axis.truncate(), -Vec3::Y * lengths.y);
        assert_eq!(billboard.w_axis, world.w_axis);
        assert_eq!(
            placement(SpriteFacing::Fixed, 0.0).model(world, view, Quat::IDENTITY),
            world
        );
        Ok(())
    }
}
