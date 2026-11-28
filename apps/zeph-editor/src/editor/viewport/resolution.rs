use std::time::Duration;

use eframe::egui;
use serde::{Deserialize, Serialize};
use zeph_rhi::{AntiAliasing, Extent};

use crate::preview::SIZE;

use super::super::Editor;

const WIDTH_STEP: u32 = 64;
const MIN_WIDTH: u32 = 320;
const SHRINK_MARGIN: f32 = 16.0;
const SETTLE_SECONDS: f64 = 0.15;

pub(in crate::editor) fn reduced_extent(extent: Extent) -> Extent {
    if extent.width <= 640 {
        return extent;
    }
    Extent {
        width: 640,
        height: 640 * extent.height / extent.width,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ResolutionMode {
    #[default]
    Fixed,
    Adaptive,
}

impl std::str::FromStr for ResolutionMode {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "fixed" => Ok(Self::Fixed),
            "adaptive" => Ok(Self::Adaptive),
            _ => Err("Viewport resolution mode must be fixed or adaptive"),
        }
    }
}

#[derive(Default)]
pub(in super::super) struct AdaptiveResolution {
    active: Option<Extent>,
    pending: Option<(Extent, f64)>,
}

impl AdaptiveResolution {
    fn extent(&self) -> Extent {
        self.active.unwrap_or(SIZE)
    }

    fn observe(
        &mut self,
        available: egui::Vec2,
        pixels_per_point: f32,
        now: f64,
    ) -> Option<Duration> {
        let aspect = SIZE.width as f32 / SIZE.height as f32;
        let width = available.x.min(available.y * aspect) * pixels_per_point;
        if !width.is_finite() || width <= 0.0 {
            self.pending = None;
            return None;
        }
        let width = width.clamp(MIN_WIDTH as f32, SIZE.width as f32);
        let bucket = (width.ceil() as u32).next_multiple_of(WIDTH_STEP);
        let extent = Extent {
            width: bucket,
            height: bucket * SIZE.height / SIZE.width,
        };
        let Some(active) = self.active else {
            self.active = Some(extent);
            return None;
        };
        // A little hysteresis keeps nearby dock widths from alternating attachments.
        if active == extent
            || (extent.width < active.width
                && width > active.width.saturating_sub(WIDTH_STEP) as f32 - SHRINK_MARGIN)
        {
            self.pending = None;
            return None;
        }
        let deadline = match self.pending {
            Some((candidate, deadline)) if candidate == extent => deadline,
            _ => {
                let deadline = now + SETTLE_SECONDS;
                self.pending = Some((extent, deadline));
                deadline
            }
        };
        if now >= deadline {
            self.active = Some(extent);
            self.pending = None;
            None
        } else {
            Some(Duration::from_secs_f64(deadline - now))
        }
    }
}

impl Editor {
    pub(in super::super) fn lightweight_preview_active(&self) -> bool {
        self.extensions.current().lightweight_preview
            && !self.play.active()
            && !self.motion_vectors
            && self.viewport_ascii_source().is_none()
            && self.runtime_ui_preview().is_none()
    }

    pub(in super::super) fn preview_spatial_aa(&self) -> AntiAliasing {
        if self.lightweight_preview_active() {
            AntiAliasing::Off
        } else {
            self.anti_aliasing
        }
    }

    fn adaptive_viewport_enabled(&self) -> bool {
        self.extensions.current().viewport_resolution == ResolutionMode::Adaptive
            && self.runtime_ui_preview().is_none()
            && !self
                .play
                .session
                .as_ref()
                .is_some_and(super::super::play::Session::testing_ui)
    }

    pub(in super::super) fn preview_render_extent(&self, logical: Extent) -> Extent {
        let extent = if self.adaptive_viewport_enabled() {
            self.viewport_resolution.extent()
        } else {
            logical
        };
        if self.lightweight_preview_active() {
            reduced_extent(extent)
        } else {
            extent
        }
    }

    pub(super) fn update_viewport_resolution(&mut self, ui: &egui::Ui) {
        if !self.adaptive_viewport_enabled()
            || !ui.is_rect_visible(ui.available_rect_before_wrap())
            || ui.input(|input| input.pointer.any_down())
            || self.has_gesture()
        {
            self.viewport_resolution.pending = None;
            return;
        }
        let previous = self.viewport_resolution.extent();
        let repaint = self.viewport_resolution.observe(
            ui.available_size(),
            ui.ctx().pixels_per_point(),
            ui.input(|input| input.time),
        );
        self.preview_pending |= self.viewport_resolution.extent() != previous;
        if let Some(delay) = repaint {
            ui.ctx().request_repaint_after(delay);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_resolution_uses_dpi_and_preserves_aspect_with_bounds() {
        let measure = |width, height, dpi| {
            let mut state = AdaptiveResolution::default();
            assert!(state.observe(egui::vec2(width, height), dpi, 0.0).is_none());
            state.extent()
        };
        assert_eq!(
            measure(300.0, 200.0, 2.0),
            Extent {
                width: 640,
                height: 400
            }
        );
        assert_eq!(
            measure(1000.0, 230.0, 1.0),
            Extent {
                width: 384,
                height: 240
            }
        );
        assert_eq!(
            measure(20.0, 40.0, 1.0),
            Extent {
                width: 320,
                height: 200
            }
        );
        assert_eq!(measure(1400.0, 1000.0, 2.0), SIZE);
        assert_eq!(measure(0.0, 200.0, 1.0), SIZE);
    }

    #[test]
    fn adaptive_resolution_debounces_changes_and_ignores_threshold_jitter() {
        let mut state = AdaptiveResolution::default();
        let resize = |state: &mut AdaptiveResolution, width, time| {
            state.observe(egui::vec2(width, 500.0), 1.0, time)
        };
        resize(&mut state, 570.0, 0.0);
        assert_eq!(state.extent().width, 576);
        assert!(resize(&mut state, 505.0, 1.0).is_none());
        assert!(resize(&mut state, 480.0, 2.0).is_some());
        assert!(resize(&mut state, 410.0, 2.1).is_some());
        assert!(resize(&mut state, 410.0, 2.2).is_some());
        assert_eq!(state.extent().width, 576);
        assert!(resize(&mut state, 410.0, 2.26).is_none());
        assert_eq!(state.extent().width, 448);
        assert!(resize(&mut state, 450.0, 3.0).is_some());
        assert!(resize(&mut state, 448.0, 3.05).is_none());
        assert_eq!(state.extent().width, 448);
    }
}
