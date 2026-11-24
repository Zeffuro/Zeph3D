use eframe::egui::{self, Color32, FontId, TextStyle};
use serde::{Deserialize, Serialize};

pub(super) const PANEL: Color32 = Color32::from_rgb(38, 40, 45);
pub(super) const VIEWPORT: Color32 = Color32::from_rgb(25, 27, 31);
pub(super) const CHROME: Color32 = Color32::from_rgb(31, 33, 37);
pub(super) const SEPARATOR: Color32 = Color32::from_rgb(66, 70, 78);
pub(super) const ACCENT: Color32 = Color32::from_rgb(145, 190, 245);
pub(super) const FOCUS: Color32 = ACCENT;
pub(super) const MUTED: Color32 = Color32::from_rgb(164, 178, 195);
pub(super) const HIDDEN: Color32 = Color32::from_rgb(146, 160, 179);
pub(super) const LOCKED: Color32 = Color32::from_rgb(171, 180, 193);
pub(super) const EDITING: Color32 = Color32::from_rgb(124, 215, 252);
pub(super) const UNSAVED: Color32 = Color32::from_rgb(244, 201, 122);
pub(super) const PLAY: Color32 = Color32::from_rgb(178, 190, 251);
pub(super) const WARNING: Color32 = Color32::from_rgb(244, 193, 111);
pub(super) const ERROR: Color32 = Color32::from_rgb(251, 161, 142);
pub(super) const RGB_CHANNELS: [Color32; 3] = [
    Color32::from_rgb(242, 142, 142),
    Color32::from_rgb(151, 207, 142),
    Color32::from_rgb(145, 190, 245),
];
pub(super) const DOCK_PADDING: i8 = 9;
pub(super) const SPLITTER_WIDTH: f32 = 4.0;
pub(super) const BRAND_SIZE: f32 = 21.0;
pub(super) const PROJECT_TITLE_SIZE: f32 = 16.0;

const TEXT: Color32 = Color32::from_rgb(228, 235, 243);
const DISABLED: Color32 = Color32::from_rgb(139, 151, 170);
const CONTROL: Color32 = Color32::from_rgb(53, 57, 65);
const CONTROL_HOVER: Color32 = Color32::from_rgb(62, 70, 83);
const SELECTION: Color32 = Color32::from_rgb(46, 69, 100);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Palette {
    #[default]
    Graphite,
    Frost,
    HighContrast,
}

impl Palette {
    pub const ALL: [Self; 3] = [Self::Graphite, Self::Frost, Self::HighContrast];

    pub fn label(self) -> &'static str {
        match self {
            Self::Graphite => "Graphite",
            Self::Frost => "Frost",
            Self::HighContrast => "High contrast",
        }
    }

    fn colors(self) -> [Color32; 7] {
        match self {
            Self::Graphite => [
                PANEL,
                VIEWPORT,
                CHROME,
                SEPARATOR,
                CONTROL,
                CONTROL_HOVER,
                SELECTION,
            ],
            Self::Frost => [
                [46, 55, 70],
                [26, 34, 47],
                [34, 43, 57],
                [80, 95, 116],
                [57, 70, 89],
                [73, 89, 113],
                [46, 72, 114],
            ]
            .map(|[r, g, b]| Color32::from_rgb(r, g, b)),
            Self::HighContrast => [
                [30, 32, 38],
                [15, 17, 22],
                [23, 24, 29],
                [124, 132, 147],
                [51, 55, 66],
                [68, 78, 96],
                [42, 69, 119],
            ]
            .map(|[r, g, b]| Color32::from_rgb(r, g, b)),
        }
    }
}

pub(super) fn chrome(ui: &egui::Ui) -> Color32 {
    ui.visuals().widgets.noninteractive.weak_bg_fill
}

pub(super) fn configure(ctx: &egui::Context, palette: Palette) {
    let id = egui::Id::new("zeph-editor-palette");
    if ctx.data(|data| data.get_temp::<Palette>(id)) == Some(palette) {
        return;
    }
    ctx.data_mut(|data| data.insert_temp(id, palette));
    let [
        panel,
        viewport,
        chrome,
        separator,
        control,
        control_hover,
        selection,
    ] = palette.colors();
    let theme = egui::Theme::Dark;
    let mut style = (*ctx.style_of(theme)).clone();
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(11.0)),
        (TextStyle::Body, FontId::proportional(13.0)),
        (TextStyle::Button, FontId::proportional(13.0)),
        (TextStyle::Heading, FontId::proportional(16.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = panel;
    visuals.window_fill = panel;
    visuals.extreme_bg_color = viewport;
    visuals.selection.bg_fill = selection;
    visuals.selection.stroke.color = ACCENT;
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(MUTED);
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = ERROR;
    visuals.widgets.noninteractive.fg_stroke.color = DISABLED;
    visuals.widgets.noninteractive.bg_stroke.color = separator;
    visuals.widgets.noninteractive.weak_bg_fill = chrome;
    visuals.widgets.inactive.bg_fill = control;
    visuals.widgets.inactive.weak_bg_fill = control;
    visuals.widgets.hovered.bg_fill = control_hover;
    visuals.widgets.hovered.weak_bg_fill = control_hover;
    visuals.widgets.active.bg_fill = control_hover;
    visuals.widgets.active.weak_bg_fill = CONTROL_HOVER;
    visuals.widgets.active.bg_stroke.color = FOCUS;
    style.visuals = visuals;
    ctx.set_style_of(theme, style);
    ctx.set_theme(theme);
}
