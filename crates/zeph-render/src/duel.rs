use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::EntityScene;

pub use zeph_gameplay::duel::{DuelBox, DuelInputFrame, DuelRules, DuelSnapshot, DuelStrike};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DuelSettings {
    pub fighters: [String; 2],
    pub units_per_world: u16,
    #[serde(default)]
    pub show_boxes: bool,
    pub rules: DuelRules,
}

impl DuelSettings {
    pub(crate) fn validate(&self, scene: &EntityScene) -> Result<()> {
        self.rules.validate()?;
        ensure!(
            scene.character.is_none() && scene.navigation.is_none(),
            "duel, character and navigation controllers require separate scenes"
        );
        ensure!(
            self.fighters[0] != self.fighters[1],
            "the fighters must be distinct"
        );
        ensure!(
            self.units_per_world > 0,
            "duel scale requires positive units per world unit"
        );
        ensure!(
            (0.25..=100.0).contains(&self.stage_half_width()),
            "duel half width must be between 0.25 and 100 world units"
        );
        for id in &self.fighters {
            let entity = scene
                .entities
                .iter()
                .find(|entity| entity.id == *id)
                .with_context(|| format!("unknown duel fighter {id:?}"))?;
            ensure!(
                entity.parent.is_none(),
                "duel fighter {id:?} must be a root"
            );
        }
        Ok(())
    }

    pub(crate) fn stage_half_width(&self) -> f32 {
        self.rules.arena_half_width as f32 / f32::from(self.units_per_world)
    }

    pub fn default_rules() -> DuelRules {
        DuelRules {
            max_health: 100,
            arena_half_width: 4400,
            spawn_distance: 2300,
            walk_speed: 72,
            push_half_width: 280,
            input_buffer_ticks: 8,
            round_ticks: 3600,
            hurtbox: DuelBox {
                x: 0,
                y: 740,
                half_width: 320,
                half_height: 720,
            },
            strike: DuelStrike {
                startup: 6,
                active: 3,
                recovery: 14,
                hitstop: 5,
                hitstun: 16,
                damage: 25,
                hitbox: DuelBox {
                    x: 630,
                    y: 760,
                    half_width: 420,
                    half_height: 230,
                },
            },
        }
    }
}
