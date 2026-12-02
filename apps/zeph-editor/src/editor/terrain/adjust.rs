use eframe::egui::{Pos2, Rect};

use super::{BrushMode, Tools};

pub(super) const RADIUS: std::ops::RangeInclusive<f32> = 0.125..=16.0;
pub(super) const STRENGTH: std::ops::RangeInclusive<f32> = 0.0..=8.0;

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Radius,
    Strength,
}

#[derive(Clone, Copy)]
pub(super) struct Adjustment {
    kind: Kind,
    pub(super) anchor: Pos2,
    pub(super) rect: Rect,
    original: f32,
}

impl Adjustment {
    pub(super) fn new(kind: Kind, anchor: Pos2, rect: Rect, tools: &Tools) -> Self {
        Self {
            kind,
            anchor,
            rect,
            original: match kind {
                Kind::Radius => tools.radius,
                Kind::Strength => tools.strength(),
            },
        }
    }

    pub(super) fn update(self, x: f32, tools: &mut Tools) {
        let delta = (x - self.anchor.x) * 0.025;
        match self.kind {
            Kind::Radius => {
                tools.radius = (self.original + delta).clamp(*RADIUS.start(), *RADIUS.end())
            }
            Kind::Strength => {
                let (delta, limit) = match tools.mode {
                    BrushMode::Sculpt => (delta, *STRENGTH.end()),
                    BrushMode::Paint => (delta * 0.25, 1.0),
                };
                let strength = (self.original.abs() + delta).clamp(0.0, limit);
                tools.set_strength(strength.copysign(self.original));
            }
        }
    }

    pub(super) fn restore(self, tools: &mut Tools) {
        match self.kind {
            Kind::Radius => tools.radius = self.original,
            Kind::Strength => tools.set_strength(self.original),
        }
    }

    pub(super) fn label(self, tools: &Tools) -> String {
        match self.kind {
            Kind::Radius => format!("Radius {:.2} m", tools.radius),
            Kind::Strength if tools.mode == BrushMode::Paint => {
                format!("Opacity {:.0}%", tools.opacity.abs() * 100.0)
            }
            Kind::Strength => format!("Strength {:.2} m", tools.amount.abs()),
        }
    }
}
