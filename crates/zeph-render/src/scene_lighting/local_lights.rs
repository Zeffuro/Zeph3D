use glam::{DAffine3, DMat3, Mat4, Vec3};
use zeph_rhi::{LocalLightUniform, LocalShadowUniform, MAX_LOCAL_LIGHTS};
use zeph_scene::{EntityId, Runtime};

use super::{LocalLight, local_shadow};

#[derive(Default)]
pub(super) struct PackedLocalLights {
    pub(super) count: u32,
    pub(super) lights: [LocalLightUniform; MAX_LOCAL_LIGHTS],
    pub(super) shadows: LocalShadowUniform,
}

impl PackedLocalLights {
    fn append(&mut self, light: &LocalLight, mut uniform: LocalLightUniform) {
        if light.casts_shadows {
            local_shadow::append(light, &mut uniform, &mut self.shadows);
        }
        self.lights[self.count as usize] = uniform;
        self.count += 1;
    }
}

#[derive(Default)]
pub(super) struct PreparedLocalLights {
    pub(super) packed: PackedLocalLights,
    mixed: Option<Box<[PreparedLight]>>,
}

struct PreparedLight {
    authored: LocalLight,
    attachment: Option<Attachment>,
    uniform: Option<LocalLightUniform>,
}

struct Attachment {
    entity: EntityId,
    transform: Option<Mat4>,
    local_uniform: LocalLightUniform,
}

impl PreparedLocalLights {
    pub(super) fn new(lights: &[LocalLight], entity_id: impl Fn(&str) -> Option<EntityId>) -> Self {
        let mut prepared = Self::default();
        let active = lights
            .iter()
            .filter(|light| light.enabled && light.intensity > 0.0);
        if active.clone().any(|light| light.attached_to.is_some()) {
            prepared.mixed = Some(
                active
                    .filter_map(|light| {
                        let (attachment, uniform) = if let Some(id) = &light.attached_to {
                            (
                                Some(Attachment {
                                    entity: entity_id(id)?,
                                    transform: None,
                                    local_uniform: light.uniform(),
                                }),
                                None,
                            )
                        } else {
                            let uniform = light.uniform();
                            prepared.packed.append(light, uniform);
                            (None, Some(uniform))
                        };
                        Some(PreparedLight {
                            authored: light.clone(),
                            attachment,
                            uniform,
                        })
                    })
                    .collect(),
            );
        } else {
            for light in active {
                prepared.packed.append(light, light.uniform());
            }
        }
        prepared
    }

    pub(super) fn update_attachments(&mut self, runtime: &Runtime) {
        let Some(mixed) = &mut self.mixed else {
            return;
        };
        let mut changed = false;
        for light in &mut **mixed {
            let Some(attachment) = &mut light.attachment else {
                continue;
            };
            let transform = runtime
                .extracted_transform(attachment.entity)
                .filter(|transform| transform.is_finite());
            if attachment.transform != transform {
                attachment.transform = transform;
                light.uniform = transform.and_then(|transform| {
                    resolve(&light.authored, attachment.local_uniform, transform)
                });
                changed = true;
            }
        }
        if changed {
            self.packed = PackedLocalLights::default();
            for light in &**mixed {
                if let Some(uniform) = light.uniform {
                    self.packed.append(&light.authored, uniform);
                }
            }
        }
    }
}

pub(super) fn resolve(
    light: &LocalLight,
    mut uniform: LocalLightUniform,
    transform: Mat4,
) -> Option<LocalLightUniform> {
    // Wide intermediates preserve directions after large or tiny affine scales.
    let transform = DAffine3::from_mat4(transform.as_dmat4());
    let position = transform.transform_point3(Vec3::from_array(light.position).as_dvec3());
    if !position.is_finite() || position.abs().max_element() > 10_000.0 {
        return None;
    }
    uniform.position_range = position.as_vec3().extend(light.range).to_array();
    if let Some(spot) = &light.spot
        && transform.matrix3 != DMat3::IDENTITY
    {
        let direction = transform
            .transform_vector3(Vec3::from_array(spot.direction).as_dvec3())
            .try_normalize()?;
        uniform.direction_inner_cos = direction
            .as_vec3()
            .extend(uniform.direction_inner_cos[3])
            .to_array();
    }
    Some(uniform)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SpotCone;

    #[test]
    fn translation_preserves_direction_bits_and_affine_scale_normalizes_safely() {
        let mut light = LocalLight {
            name: "Spot".into(),
            attached_to: Some("anchor".into()),
            position: [0.0; 3],
            color: [1.0; 3],
            intensity: 1.0,
            range: 8.0,
            enabled: true,
            casts_shadows: true,
            spot: Some(SpotCone {
                direction: [7.0, 3.0, 1.0],
                inner_degrees: 10.0,
                outer_degrees: 30.0,
            }),
        };
        let authored = light.uniform();
        let translated = resolve(&light, authored, Mat4::from_translation(Vec3::X)).unwrap();
        assert_eq!(
            translated.direction_inner_cos.map(f32::to_bits),
            authored.direction_inner_cos.map(f32::to_bits)
        );
        light.spot.as_mut().unwrap().direction = [f32::from_bits(1), 0.0, 0.0];
        let authored = light.uniform();
        let tiny = resolve(&light, authored, Mat4::from_scale(Vec3::splat(1e-30))).unwrap();
        assert_eq!(Vec3::from_slice(&tiny.direction_inner_cos), Vec3::X);
        let collapsed = Mat4::from_scale(Vec3::new(0.0, 1.0, 1.0));
        assert!(resolve(&light, authored, collapsed).is_none());
    }
}
