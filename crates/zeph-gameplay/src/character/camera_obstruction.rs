use glam::Vec3;

const MAX_RAISED_PITCH: f32 = 75.0_f32.to_radians();
const RAISE_PITCH_STEP: f32 = 10.0_f32.to_radians();
const MIN_RAISED_DISTANCE: f32 = 0.65;

#[derive(Clone, Copy)]
pub struct CameraClearance {
    pub direction: Vec3,
    pub pitch: f32,
    pub distance: f32,
}

impl CameraClearance {
    fn horizontal_distance(self) -> f32 {
        self.distance * self.pitch.cos()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraRaise {
    lift: f32,
    raising: bool,
}

impl CameraRaise {
    pub fn resolve<E>(
        &mut self,
        base: CameraClearance,
        requested_distance: f32,
        return_fraction: f32,
        mut cast_at_pitch: impl FnMut(f32) -> Result<CameraClearance, E>,
    ) -> Result<CameraClearance, E> {
        let threshold = if self.raising && return_fraction < 1.0 {
            0.60
        } else {
            0.45
        };
        let (desired, raising) = if base.distance < requested_distance * threshold {
            let Some(raised) = find_raised_view(base, requested_distance, &mut cast_at_pitch)?
            else {
                *self = Self::default();
                return Ok(base);
            };
            (raised, true)
        } else {
            (base, false)
        };
        let resolved = if return_fraction == 1.0 {
            desired
        } else {
            let desired_lift = desired.pitch - base.pitch;
            let pitch = (base.pitch + (self.lift + (desired_lift - self.lift) * return_fraction))
                .min(MAX_RAISED_PITCH.max(base.pitch));
            let blended = if pitch == desired.pitch {
                desired
            } else if pitch == base.pitch {
                base
            } else {
                cast_at_pitch(pitch)?
            };
            let keep_blended = if raising {
                useful_raise(base, blended, requested_distance)
            } else {
                blended.distance >= base.distance * 0.85
            };
            if keep_blended { blended } else { desired }
        };
        *self = Self {
            lift: resolved.pitch - base.pitch,
            raising,
        };
        Ok(resolved)
    }
}

fn find_raised_view<E>(
    base: CameraClearance,
    requested_distance: f32,
    cast_at_pitch: &mut impl FnMut(f32) -> Result<CameraClearance, E>,
) -> Result<Option<CameraClearance>, E> {
    let mut best: Option<CameraClearance> = None;
    for step in 1..=6 {
        let pitch = (base.pitch + RAISE_PITCH_STEP * step as f32).min(MAX_RAISED_PITCH);
        if pitch <= base.pitch {
            break;
        }
        let candidate = cast_at_pitch(pitch)?;
        if useful_raise(base, candidate, requested_distance) {
            if candidate.distance >= requested_distance * 0.9 {
                return Ok(Some(candidate));
            }
            if best.is_none_or(|best| candidate.distance > best.distance) {
                best = Some(candidate);
            }
        }
        if pitch == MAX_RAISED_PITCH {
            break;
        }
    }
    Ok(best)
}

fn useful_raise(
    base: CameraClearance,
    candidate: CameraClearance,
    requested_distance: f32,
) -> bool {
    // A steeper ray toward the same wall can be longer without adding room behind the actor.
    candidate.distance >= requested_distance * MIN_RAISED_DISTANCE
        && candidate.horizontal_distance() > base.horizontal_distance() * 1.1
}
