use eframe::egui;
use zeph_render::settings::{
    Capabilities, DlssModel, FoliageDensityMode, FrameGeneration, FrameLimit, RenderScale,
    Resolution, ResolvedSettings, SceneEffect, SettingId, SettingsLayers, SettingsPatch,
    SettingsSource, Sourced, Upscaling, VSync, WindowMode,
};
use zeph_rhi::{AntiAliasing, ReflexMode};

pub(super) fn panel(ui: &mut egui::Ui, mut draft: SettingsPatch) -> SettingsPatch {
    ui.horizontal_wrapped(|ui| {
        if ui.button("Engine / Scene defaults").on_hover_text("Clear all project player overrides.").clicked() {
            draft = SettingsPatch::default();
        }
        if ui.button("Highest").on_hover_text("Use native resolution, 4× MSAA, full foliage and authored scene effects. Display preferences stay as set.").clicked() {
            draft = draft.highest_graphics();
        }
    });
    ui.add_space(8.0);
    ui.strong("Display");
    grid(ui, "player-display", |ui| {
        choice(
            ui,
            SettingId::WindowMode,
            &mut draft.window_mode,
            "Engine default",
            [
                (WindowMode::Windowed, "Windowed"),
                (WindowMode::Borderless, "Borderless"),
            ],
        );
        let metadata = SettingId::Resolution.metadata();
        ui.label(metadata.label).on_hover_text(metadata.help);
        ui.horizontal(|ui| {
            let mut override_size = draft.resolution.is_some();
            if ui
                .checkbox(&mut override_size, "Custom")
                .on_hover_text(metadata.help)
                .changed()
            {
                draft.resolution = override_size.then(|| Resolution::new(960, 600).unwrap());
            }
            if let Some(resolution) = draft.resolution {
                let extent = resolution.extent();
                let (mut width, mut height) = (extent.width, extent.height);
                ui.add(
                    egui::DragValue::new(&mut width)
                        .range(1..=4096)
                        .suffix(" px wide"),
                );
                ui.add(
                    egui::DragValue::new(&mut height)
                        .range(1..=4096)
                        .suffix(" px high"),
                );
                draft.resolution = Resolution::new(width, height).ok();
            }
        });
        ui.end_row();
        choice(
            ui,
            SettingId::VSync,
            &mut draft.vsync,
            "Engine default",
            VSync::ALL.map(|value| (value, value.label())),
        );
        choice(
            ui,
            SettingId::FrameLimit,
            &mut draft.frame_limit,
            "Engine default",
            FrameLimit::ALL.map(|value| (value, value.label())),
        );
    });
    ui.add_space(12.0);
    ui.strong("Rendering");
    grid(ui, "player-rendering", |ui| {
        choice(
            ui,
            SettingId::AntiAliasing,
            &mut draft.anti_aliasing,
            "Engine default",
            [
                (AntiAliasing::Off, "Off"),
                (AntiAliasing::Msaa4x, "4× MSAA"),
                (AntiAliasing::Fxaa, "FXAA"),
                (AntiAliasing::Taa, "TAA"),
            ],
        );
        choice(
            ui,
            SettingId::Upscaling,
            &mut draft.upscaling,
            "Engine default",
            [
                Upscaling::Off,
                Upscaling::DlssQuality,
                Upscaling::DlssBalanced,
                Upscaling::DlssPerformance,
                Upscaling::FsrQuality,
                Upscaling::XessQuality,
                Upscaling::XessBalanced,
                Upscaling::XessPerformance,
            ]
            .map(|mode| (mode, mode.label())),
        );
        render_scale(ui, &mut draft);
        choice_row(
            ui,
            SettingId::DlssModel,
            &mut draft.dlss_model,
            "Engine default",
            DlssModel::ALL.map(|model| (model, model.label())),
            draft.upscaling.is_some_and(Upscaling::is_dlss),
        );
        choice(
            ui,
            SettingId::Reflex,
            &mut draft.reflex,
            "Engine default",
            [
                (ReflexMode::Off, "Off"),
                (ReflexMode::On, "On"),
                (ReflexMode::Boost, "On + Boost"),
            ],
        );
        choice(
            ui,
            SettingId::FrameGeneration,
            &mut draft.frame_generation,
            "Engine default",
            [(FrameGeneration::Off, "Off"), (FrameGeneration::On, "On")],
        );
    });
    ui.add_space(12.0);
    ui.strong("Scene effects");
    effects(ui, &mut draft, SettingsLayers::default().effective(), None);
    draft
}

fn render_scale(ui: &mut egui::Ui, draft: &mut SettingsPatch) {
    let enabled = draft
        .upscaling
        .is_some_and(|mode| mode.is_xess() || mode.is_dlss());
    let percent = draft
        .render_scale
        .and_then(RenderScale::percent)
        .unwrap_or(60);
    let custom = RenderScale::from_percent(percent).unwrap();
    choice_row(
        ui,
        SettingId::RenderScale,
        &mut draft.render_scale,
        "Engine default",
        [
            (RenderScale::RECOMMENDED, "SDK recommended"),
            (custom, "Custom"),
        ],
        enabled,
    );
    if let Some(mut percent) = draft.render_scale.and_then(RenderScale::percent) {
        ui.label("Input percentage");
        if ui
            .add_enabled(
                enabled,
                egui::DragValue::new(&mut percent)
                    .range(RenderScale::MIN_PERCENT..=RenderScale::MAX_PERCENT)
                    .suffix("%"),
            )
            .changed()
        {
            draft.render_scale = Some(RenderScale::from_percent(percent).unwrap());
        }
        ui.end_row();
    }
}

pub(super) fn effects(
    ui: &mut egui::Ui,
    draft: &mut SettingsPatch,
    inherited: ResolvedSettings,
    capabilities: Option<Capabilities>,
) {
    grid(ui, "player-effects", |ui| {
        let choices = [
            (SceneEffect::Authored, "Use scene settings"),
            (SceneEffect::Off, "Off"),
        ];
        for (id, value, fallback) in [
            (
                SettingId::AmbientOcclusion,
                &mut draft.ambient_occlusion,
                inherited.ambient_occlusion,
            ),
            (SettingId::Fog, &mut draft.fog, inherited.fog),
            (SettingId::Bloom, &mut draft.bloom, inherited.bloom),
            (SettingId::Shadows, &mut draft.shadows, inherited.shadows),
        ] {
            effect_choice(
                ui,
                id,
                value,
                fallback,
                capabilities.is_some(),
                capabilities.and_then(|caps| id.unavailable(&inherited, caps)),
                choices,
            );
        }
        let id = SettingId::FoliageDensity;
        effect_choice(
            ui,
            id,
            &mut draft.foliage_density,
            inherited.foliage_density,
            capabilities.is_some(),
            capabilities.and_then(|caps| id.unavailable(&inherited, caps)),
            [FoliageDensityMode::Authored, FoliageDensityMode::Full]
                .map(|mode| (mode, mode.label())),
        );
    });
}

fn effect_choice<T: Copy + PartialEq, const N: usize>(
    ui: &mut egui::Ui,
    id: SettingId,
    value: &mut Option<T>,
    fallback: Sourced<T>,
    preview: bool,
    reason: Option<&str>,
    choices: [(T, &str); N],
) {
    let owner = if fallback.source == SettingsSource::Project {
        "Project default"
    } else {
        "Engine default"
    };
    if !preview {
        choice(ui, id, value, owner, choices);
        return;
    }
    let label = choices
        .iter()
        .find_map(|&(value, label)| (value == fallback.value).then_some(label));
    let inherited = label.map_or_else(|| owner.into(), |label| format!("{owner} ({label})"));
    let response = choice_row(ui, id, value, &inherited, choices, reason.is_none());
    if let Some(reason) = reason {
        response.on_disabled_hover_text(reason);
    }
}

fn choice<T: Copy + PartialEq, const N: usize>(
    ui: &mut egui::Ui,
    id: SettingId,
    active: &mut Option<T>,
    inherited: &str,
    choices: [(T, &str); N],
) {
    choice_row(ui, id, active, inherited, choices, true);
}

fn choice_row<T: Copy + PartialEq, const N: usize>(
    ui: &mut egui::Ui,
    id: SettingId,
    active: &mut Option<T>,
    inherited: &str,
    choices: [(T, &str); N],
    enabled: bool,
) -> egui::Response {
    let metadata = id.metadata();
    ui.add_enabled(enabled, egui::Label::new(metadata.label))
        .on_hover_text(metadata.help);
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            let selected = choices
                .iter()
                .find_map(|&(value, name)| (*active == Some(value)).then_some(name));
            egui::ComboBox::from_id_salt(metadata.key)
                .width(200.0)
                .selected_text(selected.unwrap_or(inherited))
                .show_ui(ui, |ui| {
                    ui.selectable_value(active, None, inherited);
                    for (value, name) in choices {
                        ui.selectable_value(active, Some(value), name);
                    }
                });
        })
        .response;
    ui.end_row();
    response
}

fn grid(ui: &mut egui::Ui, id: &str, content: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .min_col_width(154.0)
        .spacing([16.0, 8.0])
        .show(ui, content);
}
