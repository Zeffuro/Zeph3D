use eframe::egui;
use zeph_render::{HdrSettings, ShadowCascadeSettings, SunPreview};

use super::number;

#[derive(Clone, Copy, PartialEq)]
struct Sun {
    direction: Option<[f32; 3]>,
    intensity: f32,
    fill: f32,
    exposure: f32,
}

impl Sun {
    fn read(settings: &HdrSettings) -> Self {
        Self {
            direction: settings.sun_direction,
            intensity: settings.sun_intensity,
            fill: settings.environment_intensity,
            exposure: settings.exposure_ev,
        }
    }

    fn write(self, settings: &mut HdrSettings) {
        settings.sun_direction = self.direction;
        settings.sun_intensity = self.intensity;
        settings.environment_intensity = self.fill;
        settings.exposure_ev = self.exposure;
    }
}

pub(in crate::editor) struct LightingDraft {
    pub(super) settings: HdrSettings,
    looks: [Sun; 3],
    headings: [f32; 3],
    selected: usize,
    pub(super) original: bool,
}

impl LightingDraft {
    pub(super) fn new(current: &HdrSettings) -> Self {
        Self {
            settings: current.clone(),
            looks: Self::defaults(current),
            headings: [0.0; 3],
            selected: 0,
            original: false,
        }
    }

    fn defaults(current: &HdrSettings) -> [Sun; 3] {
        let custom = Sun::read(current);
        [
            custom,
            Sun {
                direction: Some([-0.84, 0.49, 0.23]),
                intensity: 3.1,
                fill: 1.0,
                ..custom
            },
            Sun {
                direction: Some([0.42, 0.65, -0.63]),
                intensity: 0.18,
                fill: 0.22,
                ..custom
            },
        ]
    }

    fn select(&mut self, next: usize) {
        self.looks[self.selected] = Sun::read(&self.settings);
        self.looks[next].write(&mut self.settings);
        self.selected = next;
        self.original = false;
    }

    pub(super) fn preview(&self) -> Option<SunPreview> {
        if self.original {
            return None;
        }
        SunPreview::from_hdr(&self.settings)
    }

    pub(super) fn controls(&mut self, ui: &mut egui::Ui, current: &HdrSettings) {
        ui.horizontal_wrapped(|ui| {
            for (index, label) in ["Custom", "Day", "Night"].into_iter().enumerate() {
                if ui.selectable_label(!self.original && self.selected == index, label).clicked() {
                    self.select(index);
                }
            }
        }).response.on_hover_text("Compare lighting on the same camera. Each choice keeps its adjustments until you apply or revert.");
        if self.settings == *current {
            self.original = false;
        }
        ui.add_enabled(
            self.settings != *current,
            egui::Checkbox::new(&mut self.original, "Show original"),
        )
        .on_hover_text("Temporarily use the scene’s applied lighting.");
        ui.add_enabled_ui(!self.original, |ui| {
            let draft = &mut self.settings;
            number(ui, "Exposure (EV)", &mut draft.exposure_ev, -8.0..=8.0, 0.05);
            number(ui, "Sun intensity", &mut draft.sun_intensity, 0.0..=100.0, 0.05);
            slider(ui, "Sky fill", &mut draft.environment_intensity, 0.0..=4.0, "×")
                .on_hover_text("Ambient and reflected environment light. The sky image and direct lights stay unchanged.");
            let mut fixed = draft.sun_direction.is_some();
            if ui.checkbox(&mut fixed, "Set sun direction").changed() {
                draft.sun_direction = fixed.then(|| direction(-0.78_f32.to_degrees(), 45.0));
            }
            if let Some(vector) = &mut draft.sun_direction {
                direction_controls(ui, vector, &mut self.headings[self.selected]);
            }
            shadow_quality(ui, &mut draft.shadow_cascades);
        });
    }

    pub(super) fn actions(&mut self, ui: &mut egui::Ui, current: &HdrSettings) -> bool {
        let changed = self.settings != *current;
        let valid = SunPreview::from_hdr(&self.settings).is_some();
        if !valid {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Check sun direction and cascade ranges. Showing original lighting.",
            );
        } else if changed && !self.original {
            ui.weak("Preview only · Apply before saving or playing");
        }
        ui.horizontal_wrapped(|ui| {
            let apply = ui
                .add_enabled(
                    changed && valid && !self.original,
                    egui::Button::new("Apply HDR settings"),
                )
                .clicked();
            if ui
                .add_enabled(
                    changed || self.selected != 0 || self.looks != Self::defaults(current),
                    egui::Button::new("Revert changes"),
                )
                .clicked()
            {
                *self = Self::new(current);
            }
            apply
        })
        .inner
    }
}

fn slider(
    ui: &mut egui::Ui,
    name: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
) -> egui::Response {
    ui.horizontal(|ui| {
        let label = ui.label(name);
        ui.spacing_mut().slider_width = (ui.available_width() - 66.0).clamp(34.0, 125.0);
        ui.add(
            egui::Slider::new(value, range)
                .clamping(egui::SliderClamping::Edits)
                .suffix(suffix)
                .max_decimals(2),
        )
        .labelled_by(label.id)
    })
    .inner
}

fn direction(azimuth: f32, elevation: f32) -> [f32; 3] {
    let (x, z) = azimuth.to_radians().sin_cos();
    let x = if azimuth.abs() == 180.0 {
        0.0_f32.copysign(azimuth)
    } else {
        x
    };
    let (y, radius) = elevation.to_radians().sin_cos();
    let radius = radius.max(0.0);
    [x * radius, y, z * radius]
}

fn heading([x, _, z]: [f32; 3], previous: f32) -> f32 {
    if x == 0.0 && z == 0.0 {
        previous
    } else {
        x.atan2(z).to_degrees()
    }
}

fn direction_controls(ui: &mut egui::Ui, vector: &mut [f32; 3], previous: &mut f32) {
    let [x, y, z] = *vector;
    let mut azimuth = heading(*vector, *previous);
    let mut elevation = y.atan2(x.hypot(z)).to_degrees();
    let horizontal = slider(ui, "Azimuth", &mut azimuth, -180.0..=180.0, "°");
    let vertical = slider(ui, "Elevation", &mut elevation, -90.0..=90.0, "°");
    if horizontal.changed() || vertical.changed() {
        *vector = direction(azimuth, elevation);
    }
    *previous = azimuth;
    ui.collapsing("Direction vector", |ui| {
        ui.horizontal_wrapped(|ui| {
            for (axis, value) in ["X", "Y", "Z"].into_iter().zip(vector) {
                crate::editor::theme::axis_drag(ui, axis, egui::DragValue::new(value).speed(0.01));
            }
        });
    });
}

fn shadow_quality(ui: &mut egui::Ui, settings: &mut Option<ShadowCascadeSettings>) {
    ui.label("Directional shadows");
    let cascades = settings.is_some_and(|s| s.enabled);
    ui.horizontal_wrapped(|ui| {
        for (enabled, label, tip) in [
            (false, "Single map", "Cover all casters with one map."),
            (
                true,
                "Two cascades",
                "Use a closer map for nearby detail. Edit the split under Lighting and shadows.",
            ),
        ] {
            if ui
                .selectable_label(enabled == cascades, label)
                .on_hover_text(tip)
                .clicked()
                && cascades != enabled
            {
                settings.get_or_insert_with(Default::default).enabled = enabled;
            }
        }
    });
}

#[test]
fn lighting_workbench_retains_heading_at_vertical_and_wrap_boundaries() {
    for elevation in [-90.0, 90.0] {
        assert_eq!(heading(direction(36.0, elevation), 36.0), 36.0);
    }
    for azimuth in [-180.0, 180.0] {
        assert_eq!(heading(direction(azimuth, 0.0), 0.0), azimuth);
    }
}
