use anyhow::Result;
use glam::{Mat4, Vec3};
use zeph_asset::{
    AnimationClip, JointKeyframe, JointTransform, MeshMaterial, MeshVertex, SkeletonJoint,
    SkinAsset, SkinVertex,
};

const JOINTS: [(&str, [f32; 3]); 5] = [
    ("Pelvis", [0.0, 0.73, 0.0]),
    ("Left shoulder", [-0.26, 0.48, 0.0]),
    ("Right shoulder", [0.26, 0.48, 0.0]),
    ("Left hip", [-0.12, 0.0, 0.0]),
    ("Right hip", [0.12, 0.0, 0.0]),
];

const SUIT: [f32; 4] = [0.10, 0.45, 0.53, 1.0];
const DARK: [f32; 4] = [0.11, 0.20, 0.24, 1.0];
const LIGHT: [f32; 4] = [0.93, 0.74, 0.34, 1.0];

pub(super) fn build() -> Result<SkinAsset> {
    let joints: Vec<_> = JOINTS
        .iter()
        .enumerate()
        .map(|(index, (_, position))| SkeletonJoint {
            parent: (index != 0).then_some(0),
            rest: JointTransform {
                translation: *position,
                ..Default::default()
            },
        })
        .collect();
    let pelvis = Vec3::from_array(JOINTS[0].1);
    let positions: Vec<_> = joints
        .iter()
        .map(|joint| {
            Vec3::from_array(joint.rest.translation) + joint.parent.map_or(Vec3::ZERO, |_| pelvis)
        })
        .collect();
    let inverse_bind = positions
        .iter()
        .map(|position| Mat4::from_translation(-*position).to_cols_array_2d())
        .collect();

    let fall = Pose {
        spread: 4,
        legs: [-2, 2],
        ..Pose::default()
    };
    let rest = Pose::default();
    let clips: [(&str, f32, &[Pose]); 4] = [
        (
            "Idle",
            1.6,
            &[
                rest,
                Pose {
                    sway: 1,
                    lift: 0.012,
                    ..rest
                },
                rest,
            ],
        ),
        (
            "Walk",
            0.55,
            &[
                Pose::stride(5),
                rest,
                Pose::stride(-5),
                rest,
                Pose::stride(5),
            ],
        ),
        (
            "Jump",
            0.30,
            &[
                rest,
                Pose {
                    arms: [-4, -4],
                    legs: [3, -3],
                    ..rest
                },
                Pose {
                    arms: [-6, -6],
                    legs: [4, -4],
                    ..rest
                },
            ],
        ),
        (
            "Fall",
            0.8,
            &[
                fall,
                Pose {
                    spread: 5,
                    legs: [-1, 1],
                    ..rest
                },
                fall,
            ],
        ),
    ];
    let names = clips.iter().map(|(name, ..)| (*name).to_owned()).collect();
    let clips = clips
        .into_iter()
        .map(|(_, duration, poses)| AnimationClip {
            duration,
            tracks: joints
                .iter()
                .enumerate()
                .map(|(index, joint)| {
                    poses
                        .iter()
                        .enumerate()
                        .map(|(key, pose)| JointKeyframe {
                            time: duration * (key as f32 / (poses.len() - 1) as f32),
                            transform: pose.transform(index, joint.rest),
                        })
                        .collect()
                })
                .collect(),
        })
        .collect();

    let mut mesh = Geometry::default();
    mesh.block(0, positions[0], [0.0, 0.24, 0.0], [0.205, 0.27, 0.13], SUIT);
    mesh.block(0, positions[0], [0.0, 0.63, 0.0], [0.15, 0.15, 0.125], DARK);
    mesh.block(
        0,
        positions[0],
        [0.0, 0.64, -0.126],
        [0.12, 0.055, 0.012],
        LIGHT,
    );
    for joint in [1, 2] {
        mesh.block(
            joint,
            positions[joint as usize],
            [0.0, -0.21, 0.0],
            [0.069, 0.23, 0.072],
            LIGHT,
        );
    }
    for joint in [3, 4] {
        let pivot = positions[joint as usize];
        mesh.block(joint, pivot, [0.0, -0.29, 0.0], [0.095, 0.31, 0.095], SUIT);
        mesh.block(
            joint,
            pivot,
            [0.0, -0.66, -0.052],
            [0.105, 0.07, 0.15],
            DARK,
        );
    }
    SkinAsset::new_imported(
        joints,
        clips,
        mesh.vertices,
        mesh.indices,
        MeshMaterial::default(),
        inverse_bind,
        names,
    )?
    .with_joint_names(
        JOINTS
            .iter()
            .map(|(name, _)| Some((*name).to_owned()))
            .collect(),
    )
}

#[derive(Clone, Copy, Default)]
struct Pose {
    sway: i8,
    lift: f32,
    arms: [i8; 2],
    legs: [i8; 2],
    spread: i8,
}

impl Pose {
    fn stride(angle: i8) -> Self {
        Self {
            arms: [-angle, angle],
            legs: [angle, -angle],
            lift: -0.07,
            ..Self::default()
        }
    }

    fn transform(self, index: usize, mut rest: JointTransform) -> JointTransform {
        let (axis, angle) = match index {
            0 => {
                rest.translation[1] += self.lift;
                (2, self.sway)
            }
            1 | 2 if self.spread != 0 => (
                2,
                if index == 1 {
                    -self.spread
                } else {
                    self.spread
                },
            ),
            1 | 2 => (0, self.arms[index - 1]),
            _ => (0, self.legs[index - 3]),
        };
        // Fixed half-angle pairs keep the cooked bytes independent of the platform math library.
        let [sin, cos]: [f32; 2] = [
            [0.0, 1.0],
            [0.043_619_39, 0.999_048_23],
            [0.087_155_74, 0.996_194_7],
            [0.130_526_19, 0.991_444_9],
            [0.173_648_18, 0.984_807_7],
            [0.258_819_04, 0.965_925_8],
            [0.382_683_43, 0.923_879_5],
        ][usize::from(angle.unsigned_abs())];
        rest.rotation[axis] = sin.copysign(f32::from(angle));
        rest.rotation[3] = cos;
        rest
    }
}

#[derive(Default)]
struct Geometry {
    vertices: Vec<SkinVertex>,
    indices: Vec<u32>,
}

impl Geometry {
    fn block(
        &mut self,
        joint: u16,
        pivot: Vec3,
        offset: [f32; 3],
        half: [f32; 3],
        color: [f32; 4],
    ) {
        let center = pivot + Vec3::from_array(offset);
        let half = Vec3::from_array(half);
        for (normal, right, up) in [
            (Vec3::X, Vec3::NEG_Z, Vec3::Y),
            (Vec3::NEG_X, Vec3::Z, Vec3::Y),
            (Vec3::Y, Vec3::X, Vec3::NEG_Z),
            (Vec3::NEG_Y, Vec3::X, Vec3::Z),
            (Vec3::Z, Vec3::X, Vec3::Y),
            (Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y),
        ] {
            let face = center + normal * half;
            let right = right * half;
            let up = up * half;
            let base = self.vertices.len() as u32;
            for (position, uv) in [
                (face - right - up, [0.0, 1.0]),
                (face + right - up, [1.0, 1.0]),
                (face + right + up, [1.0, 0.0]),
                (face - right + up, [0.0, 0.0]),
            ] {
                self.vertices.push(SkinVertex {
                    vertex: MeshVertex {
                        position: position.to_array(),
                        normal: normal.to_array(),
                        uv,
                        color,
                    },
                    joints: [joint, 0, 0, 0],
                    weights: [1.0, 0.0, 0.0, 0.0],
                });
            }
            self.indices
                .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
}
