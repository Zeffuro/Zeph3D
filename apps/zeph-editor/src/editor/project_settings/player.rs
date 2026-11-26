use eframe::egui;
use zeph_render::settings::{
    Capabilities, FoliageDensityMode, Resolution, ResolvedSettings, SceneEffect, SettingId,
    SettingsLayers, SettingsPatch, SettingsSource, Sourced, Upscaling, WindowMode,
};
use zeph_rhi::AntiAliasing;

pub(super) fn panel(ui: &mut egui::Ui, mut draft: SettingsPatch) -> SettingsPatch {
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
    ui.horizontal(|ui| {
        let mut override_size = draft.resolution.is_some();
        let metadata = SettingId::Resolution.metadata();
        if ui
            .checkbox(&mut override_size, metadata.label)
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
            Upscaling::FsrQuality,
        ]
        .map(|mode| (mode, mode.label())),
    );
    effects(ui, &mut draft, SettingsLayers::default().effective(), None);
    draft
}

pub(super) fn effects(
    ui: &mut egui::Ui,
    draft: &mut SettingsPatch,
    inherited: ResolvedSettings,
    capabilities: Option<Capabilities>,
) {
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
        [FoliageDensityMode::Authored, FoliageDensityMode::Full].map(|mode| (mode, mode.label())),
    );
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
    let inherited = label.map_or_else(|| owner.into(), |label| format!("{owner} · {label}"));
    let response = ui
        .add_enabled_ui(reason.is_none(), |ui| {
            choice(ui, id, value, &inherited, choices);
        })
        .response;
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
    let metadata = id.metadata();
    ui.horizontal(|ui| {
        let selected = choices
            .iter()
            .find_map(|&(value, name)| (*active == Some(value)).then_some(name));
        ui.label(metadata.label).on_hover_text(metadata.help);
        egui::ComboBox::from_id_salt(metadata.key)
            .selected_text(selected.unwrap_or(inherited))
            .show_ui(ui, |ui| {
                ui.selectable_value(active, None, inherited);
                for (value, name) in choices {
                    ui.selectable_value(active, Some(value), name);
                }
            });
    });
}
