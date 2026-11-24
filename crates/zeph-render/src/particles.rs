use anyhow::{Context, Result, ensure};
use glam::{Vec3, Vec4};
use serde::{Deserialize, Serialize};
use zeph_scene::FIXED_HZ;

use crate::{EntityScene, geometry::QUAD_VERTICES};

mod animation_burst;
pub(crate) use animation_burst::entity_burst_capacity;
pub use animation_burst::{AnimationBurstSnapshot, AnimationParticleBurst};
pub(super) use animation_burst::{BurstTrack, validate_burst_asset, validate_burst_fields};

const MAX_ACTIVE_PARTICLES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ParticleEmitterSettings {
    pub enabled: bool,
    pub seed: u32,
    pub rate: u16,
    pub lifetime_ticks: u16,
    pub max_particles: u16,
    pub velocity: [f32; 3],
    pub velocity_jitter: f32,
    pub acceleration: [f32; 3],
    pub start_size: f32,
    pub end_size: f32,
    pub start_color: [f32; 4],
    pub end_color: [f32; 4],
}

impl Default for ParticleEmitterSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            seed: 1,
            rate: 28,
            lifetime_ticks: 100,
            max_particles: 64,
            velocity: [0.0, 1.15, 0.0],
            velocity_jitter: 0.46,
            acceleration: [0.0, 0.16, 0.0],
            start_size: 0.18,
            end_size: 0.06,
            start_color: [1.0, 0.53, 0.12, 0.9],
            end_color: [0.9, 0.09, 0.035, 0.0],
        }
    }
}

impl ParticleEmitterSettings {
    pub fn validate(self) -> Result<()> {
        ensure!(
            (1..=240).contains(&self.rate),
            "particle emission rate must be in 1..=240 per second"
        );
        ensure!(
            (1..=600).contains(&self.lifetime_ticks),
            "particle lifetime must be in 1..=600 ticks"
        );
        ensure!(
            (1..=128).contains(&self.max_particles),
            "particle limit must be in 1..=128 per emitter"
        );
        ensure!(
            self.velocity
                .into_iter()
                .chain(self.acceleration)
                .all(|axis| (-32.0..=32.0).contains(&axis))
                && (0.0..=32.0).contains(&self.velocity_jitter),
            "particle velocity, jitter or acceleration is outside the supported range"
        );
        ensure!(
            [self.start_size, self.end_size]
                .into_iter()
                .all(|size| (0.005..=5.0).contains(&size)),
            "particle size must be in 0.005..=5"
        );
        ensure!(
            self.start_color
                .into_iter()
                .chain(self.end_color)
                .all(|channel| (0.0..=1.0).contains(&channel)),
            "particle colors must be linear RGBA values in 0..=1"
        );
        Ok(())
    }

    fn live_limit(self) -> usize {
        let births = (u32::from(self.rate) * u32::from(self.lifetime_ticks)).div_ceil(FIXED_HZ);
        usize::from(self.enabled) * births.min(u32::from(self.max_particles)) as usize
    }

    pub(super) fn samples(self, tick: u64) -> impl Iterator<Item = Particle> {
        let rate = u128::from(self.rate);
        let hz = u128::from(FIXED_HZ);
        let births = |tick| u128::from(tick) * rate / hz;
        let last = if self.enabled { births(tick) } else { 0 };
        let expired = births(tick.saturating_sub(u64::from(self.lifetime_ticks))).min(last);
        let before = expired.max(last.saturating_sub(u128::from(self.max_particles)));
        (before + 1..=last).map(move |ordinal| {
            let birth_tick = (ordinal * hz).div_ceil(rate);
            let age = (u128::from(tick) - birth_tick) as f32;
            self.sample_age(age, ordinal)
        })
    }

    fn sample_age(self, age: f32, ordinal: u128) -> Particle {
        let seconds = age / FIXED_HZ as f32;
        let life = age / f32::from(self.lifetime_ticks);
        let velocity =
            Vec3::from_array(self.velocity) + jitter(self.seed, ordinal) * self.velocity_jitter;
        let position =
            velocity * seconds + Vec3::from_array(self.acceleration) * (0.5 * seconds * seconds);
        let color = Vec4::from_array(self.start_color)
            .lerp(Vec4::from_array(self.end_color), life)
            .to_array();
        Particle {
            position,
            size: self.start_size + (self.end_size - self.start_size) * life,
            color,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Particle {
    pub position: Vec3,
    pub size: f32,
    pub color: [f32; 4],
}

fn jitter(seed: u32, ordinal: u128) -> Vec3 {
    let mut state = (ordinal as u64) ^ (ordinal >> 64) as u64 ^ (u64::from(seed) << 32);
    let mut sample = || {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut bits = state;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        bits ^= bits >> 31;
        ((bits >> 40) as f32) / 8_388_608.0 - 1.0
    };
    Vec3::new(sample(), sample(), sample())
}

impl EntityScene {
    pub fn particle_emitter(&self, id: &str) -> Option<&ParticleEmitterSettings> {
        self.particle_emitters.get(id)
    }

    pub(super) fn validate_particle_emitters(&self) -> Result<()> {
        ensure!(
            self.particle_emitters.len() <= self.entities.len(),
            "each emitter requires a distinct authored entity"
        );
        for (id, settings) in &self.particle_emitters {
            ensure!(
                self.entities.iter().any(|entity| &entity.id == id),
                "unknown particle emitter entity {id:?}"
            );
            settings
                .validate()
                .with_context(|| format!("particle emitter on {id:?}"))?;
        }
        ensure!(
            self.particle_vertex_budget() <= MAX_ACTIVE_PARTICLES * QUAD_VERTICES,
            "scene particle emitters exceed the limit of {MAX_ACTIVE_PARTICLES} live particles"
        );
        Ok(())
    }

    pub(super) fn particle_vertex_budget(&self) -> usize {
        self.particle_emitters
            .values()
            .map(|emitter| emitter.live_limit() * QUAD_VERTICES)
            .sum()
    }
}

#[cfg(test)]
mod tests;
