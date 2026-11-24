use glam::{Quat, Vec3};
use zeph_scene::{LocalTransform, Spin};

pub(crate) fn spin(rate: f32) -> Spin {
    let rate = f64::from(rate);
    Spin {
        yaw: 0.65,
        pitch: 0.5,
        yaw_rate: rate,
        pitch_rate: rate * 0.75,
    }
}

pub(crate) struct DemoChild {
    pub id: &'static str,
    pub name: &'static str,
    x: f32,
    scale: f32,
    roll: f32,
}

impl DemoChild {
    pub fn local(&self) -> LocalTransform {
        LocalTransform {
            translation: Vec3::new(self.x, 0.0, 0.0),
            rotation: Quat::from_rotation_z(self.roll),
            scale: Vec3::splat(self.scale),
        }
    }
}

pub(crate) const HIERARCHY_CHILDREN: [DemoChild; 2] = [
    DemoChild {
        id: "left-cube",
        name: "Left Cube",
        x: -1.25,
        scale: 0.60,
        roll: -0.15,
    },
    DemoChild {
        id: "right-cube",
        name: "Right Cube",
        x: 1.15,
        scale: 0.42,
        roll: 0.27,
    },
];
