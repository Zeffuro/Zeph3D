use anyhow::{Result, ensure};
use glam::{Vec3, Vec4};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use super::{BASE_ROUGHNESS, CELL_SIZES, MAX_SAMPLES, TerrainBrush, TerrainSettings};

pub const MAX_TERRAIN_LAYERS: usize = 4;
const WEIGHT_SUM_TOLERANCE: f64 = 4.0 * f32::EPSILON as f64;

fn default_tile_size() -> [f32; 2] {
    [2.0; 2]
}

fn is_default_tile_size(size: &[f32; 2]) -> bool {
    *size == default_tile_size()
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainLayer {
    pub name: String,
    pub color: [f32; 3],
    pub roughness: f32,
    pub weights: Vec<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_color_texture: Option<AssetId>,
    #[serde(
        default = "default_tile_size",
        skip_serializing_if = "is_default_tile_size"
    )]
    pub tile_size: [f32; 2],
}

impl TerrainLayer {
    pub fn new(name: String, color: [f32; 3], roughness: f32, samples: usize) -> Self {
        Self {
            name,
            color,
            roughness,
            weights: vec![0.0; samples],
            base_color_texture: None,
            tile_size: default_tile_size(),
        }
    }

    fn validate(&self, samples: usize) -> Result<()> {
        ensure!(
            self.name.chars().take(65).count() <= 64
                && !self.name.trim().is_empty()
                && !self.name.chars().any(char::is_control),
            "terrain layer names need 1 to 64 characters of text without control characters"
        );
        ensure!(
            self.color.iter().all(|value| (0.0..=1.0).contains(value))
                && (0.0..=1.0).contains(&self.roughness),
            "terrain layer color and roughness must be in 0..=1"
        );
        ensure!(
            self.base_color_texture
                .as_ref()
                .is_none_or(|id| id.as_str().starts_with("texture/")),
            "terrain layer base color requires a texture/ asset ID"
        );
        let largest_extent = f32::from(MAX_SAMPLES - 1) * *CELL_SIZES.end();
        ensure!(
            self.tile_size.into_iter().all(|size| {
                size.is_finite() && size > 0.0 && (largest_extent * size.recip()).is_finite()
            }),
            "terrain layer tile sizes must be finite positive metres with finite terrain UVs"
        );
        ensure!(
            self.weights.len() == samples,
            "terrain layer requires one weight for each sample"
        );
        ensure!(
            self.weights
                .iter()
                .all(|weight| (0.0..=1.0).contains(weight)),
            "terrain layer weights must be in 0..=1"
        );
        Ok(())
    }
}

impl TerrainSettings {
    pub(crate) fn texture_ids(&self) -> impl Iterator<Item = &AssetId> {
        self.layers
            .iter()
            .filter_map(|layer| layer.base_color_texture.as_ref())
    }

    pub(super) fn validate_layers(&self) -> Result<()> {
        ensure!(
            self.layers.len() <= MAX_TERRAIN_LAYERS,
            "terrain supports at most {MAX_TERRAIN_LAYERS} surface layers"
        );
        let samples = self.heights.len();
        for layer in &self.layers {
            layer.validate(samples)?;
        }
        if self.layers.len() > 1 {
            ensure!(
                (0..samples).all(|index| self.weight_sum(index) <= 1.0 + WEIGHT_SUM_TOLERANCE),
                "terrain layer weights must sum to at most 1 per sample"
            );
        }
        Ok(())
    }

    pub fn paint(&mut self, layer: usize, brush: TerrainBrush) -> Result<()> {
        self.validate()?;
        ensure!(
            layer < self.layers.len(),
            "terrain layer index is out of range"
        );
        brush.validate(1.0, "terrain paint brush")?;
        if brush.amount == 0.0 {
            return Ok(());
        }

        let opacity = f64::from(brush.amount.abs());
        let samples = brush.samples(self.origin, self.cell_size, self.width, self.heights.len());
        for (index, falloff) in samples {
            let strength = opacity * f64::from(falloff);
            if strength == 0.0 {
                continue;
            }
            if brush.amount < 0.0 {
                let weight = &mut self.layers[layer].weights[index];
                *weight = (f64::from(*weight) * (1.0 - strength)) as f32;
            } else {
                let retained = (1.0 - strength) / self.weight_sum(index).max(1.0);
                for (other, layer_weights) in self.layers.iter_mut().enumerate() {
                    let weight = &mut layer_weights.weights[index];
                    let added = if layer == other { strength } else { 0.0 };
                    *weight = (f64::from(*weight) * retained + added) as f32;
                }
            }
        }
        Ok(())
    }

    pub(super) fn surface_material(&self, index: usize, base_color: Vec3) -> Vec4 {
        let base = base_color.extend(BASE_ROUGHNESS);
        let mut total = 0.0;
        let mut painted = Vec4::ZERO;
        for layer in &self.layers {
            let weight = layer.weights[index];
            painted += Vec3::from_array(layer.color).extend(layer.roughness) * weight;
            total += weight;
        }
        if total == 0.0 {
            return base;
        }
        let mixed = (painted + base * (1.0 - total).max(0.0)) / total.max(1.0);
        mixed.clamp(Vec4::ZERO, Vec4::ONE)
    }

    fn weight_sum(&self, index: usize) -> f64 {
        self.layers
            .iter()
            .map(|layer| f64::from(layer.weights[index]))
            .sum()
    }
}
