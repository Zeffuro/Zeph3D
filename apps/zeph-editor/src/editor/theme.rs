use eframe::egui::{self, Color32, FontId, TextStyle};
use serde::{Deserialize, Serialize};

pub(super) const DOCK_PADDING: i8 = 9;
pub(super) const SPLITTER_WIDTH: f32 = 4.0;
pub(super) const BRAND_SIZE: f32 = 21.0;
pub(super) const PROJECT_TITLE_SIZE: f32 = 16.0;

pub(super) fn accessible_text_edit(
    mut response: egui::Response,
    label: &str,
    text: &mut String,
    char_limit: usize,
) -> egui::Response {
    use egui::accesskit::{Action, ActionData};

    let enabled = response.enabled();
    response.ctx.accesskit_node_builder(response.id, |node| {
        node.set_label(label);
        if enabled {
            node.add_action(Action::SetValue);
        }
    });
    if enabled {
        let replacement = response.ctx.input_mut(|input| {
            let mut replacement = None;
            input.consume_accesskit_action_requests(response.id, |request| {
                if request.action == Action::SetValue
                    && let Some(ActionData::Value(text)) = &request.data
                {
                    replacement = Some(text.clone());
                    return true;
                }
                false
            });
            replacement
        });
        if let Some(replacement) = replacement {
            let normalized = replacement.replace("\r\n", "\n").replace(['\r', '\n'], " ");
            let value: String = normalized.chars().take(char_limit).collect();
            if *text != value {
                *text = value;
                let mut state =
                    egui::TextEdit::load_state(&response.ctx, response.id).unwrap_or_default();
                let caret = egui::text::CCursor::new(text.chars().count());
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(caret)));
                state.store(&response.ctx, response.id);
                response.mark_changed();
                response.ctx.request_repaint();
            }
        }
    }
    response
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Palette {
    #[default]
    Graphite,
    Frost,
    HighContrast,
    Abyss,
    Cyberpunk,
    Dracula,
    GruvboxDark,
    Midnight,
    Monokai,
    Paper,
    Sakura,
    Snow,
}

struct Colors {
    surfaces: [u32; 7],
    text: u32,
    muted: u32,
    disabled: u32,
    accent: u32,
}

const GRAPHITE: Colors = Colors {
    surfaces: [
        0x26282d, 0x191b1f, 0x1f2125, 0x42464e, 0x353941, 0x3e4653, 0x2e4564,
    ],
    text: 0xe4ebf3,
    muted: 0xa4b2c3,
    disabled: 0x8b97aa,
    accent: 0x91bef5,
};

impl Palette {
    pub const ALL: [Self; 12] = [
        Self::Graphite,
        Self::Frost,
        Self::HighContrast,
        Self::Abyss,
        Self::Cyberpunk,
        Self::Dracula,
        Self::GruvboxDark,
        Self::Midnight,
        Self::Monokai,
        Self::Paper,
        Self::Sakura,
        Self::Snow,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Graphite => "Graphite",
            Self::Frost => "Frost",
            Self::HighContrast => "High contrast",
            Self::Abyss => "Abyss",
            Self::Cyberpunk => "Cyberpunk",
            Self::Dracula => "Dracula",
            Self::GruvboxDark => "Gruvbox Dark",
            Self::Midnight => "Midnight",
            Self::Monokai => "Monokai",
            Self::Paper => "Paper",
            Self::Sakura => "Sakura",
            Self::Snow => "Snow",
        }
    }

    fn theme(self) -> egui::Theme {
        match self {
            Self::Paper | Self::Sakura | Self::Snow => egui::Theme::Light,
            _ => egui::Theme::Dark,
        }
    }

    fn colors(self) -> Colors {
        match self {
            Self::Graphite => GRAPHITE,
            Self::Frost => Colors {
                surfaces: [
                    0x2e3746, 0x1a222f, 0x222b39, 0x505f74, 0x394659, 0x495971, 0x2e4872,
                ],
                ..GRAPHITE
            },
            Self::HighContrast => Colors {
                surfaces: [
                    0x1e2026, 0x0f1116, 0x17181d, 0x7c8493, 0x333742, 0x444e60, 0x2a4577,
                ],
                ..GRAPHITE
            },
            Self::Abyss => Colors {
                surfaces: [
                    0x11151c, 0x0b0e14, 0x161b24, 0x37475c, 0x1a2331, 0x28384e, 0x1d3b53,
                ],
                text: 0xeaf4ff,
                muted: 0xa0b3cf,
                disabled: 0x8094af,
                accent: 0x76ceff,
            },
            Self::Cyberpunk => Colors {
                surfaces: [
                    0x1e1040, 0x100922, 0x180d30, 0x67459c, 0x312056, 0x492c77, 0x4c1d75,
                ],
                text: 0xf3edff,
                muted: 0xc3b5e3,
                disabled: 0xa899ce,
                accent: 0x5dedf5,
            },
            Self::Dracula => Colors {
                surfaces: [
                    0x282a36, 0x191a21, 0x21222c, 0x56648e, 0x343748, 0x44475a, 0x483958,
                ],
                text: 0xf8f8f2,
                muted: 0xb9c4e3,
                disabled: 0x99a3bf,
                accent: 0xd7b8ff,
            },
            Self::GruvboxDark => Colors {
                surfaces: [
                    0x282522, 0x1d2021, 0x242321, 0x5e5548, 0x3c3836, 0x504945, 0x594738,
                ],
                text: 0xf4e8ce,
                muted: 0xd5c4a1,
                disabled: 0xaa9b85,
                accent: 0xffb166,
            },
            Self::Midnight => Colors {
                surfaces: [
                    0x121214, 0x070709, 0x0d0d10, 0x34343c, 0x1d1d23, 0x282831, 0x15344a,
                ],
                text: 0xf5f6fa,
                muted: 0xb0b0bd,
                disabled: 0x90909d,
                accent: 0x75baff,
            },
            Self::Monokai => Colors {
                surfaces: [
                    0x272822, 0x171814, 0x1e1f1c, 0x595747, 0x35362d, 0x474538, 0x39432e,
                ],
                text: 0xf8f8f2,
                muted: 0xc7c5aa,
                disabled: 0xa3a189,
                accent: 0xb8e854,
            },
            Self::Paper => Colors {
                surfaces: [
                    0xf3efdf, 0xfdf6e3, 0xe9e1c9, 0xada493, 0xe9e1cb, 0xe3d8bc, 0xe5d6a8,
                ],
                text: 0x302a20,
                muted: 0x575041,
                disabled: 0x6a6251,
                accent: 0x6c4a00,
            },
            Self::Sakura => Colors {
                surfaces: [
                    0xfceef2, 0xfff8fa, 0xf5dfe6, 0xc496a5, 0xf6e2e8, 0xf4d4df, 0xf1cad9,
                ],
                text: 0x462733,
                muted: 0x6d4151,
                disabled: 0x7b5260,
                accent: 0x892449,
            },
            Self::Snow => Colors {
                surfaces: [
                    0xf0f2f6, 0xffffff, 0xe2e7ef, 0xabb7c8, 0xe1e7ef, 0xd6e0ed, 0xccdef2,
                ],
                text: 0x273342,
                muted: 0x435367,
                disabled: 0x536076,
                accent: 0x234f81,
            },
        }
    }
}

fn rgb(value: u32) -> Color32 {
    let [_, r, g, b] = value.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

fn foreground(ui: &egui::Ui, dark: u32, light: u32) -> Color32 {
    rgb(if ui.visuals().dark_mode { dark } else { light })
}

pub(super) fn chrome(ui: &egui::Ui) -> Color32 {
    ui.visuals().widgets.noninteractive.weak_bg_fill
}

pub(super) fn accent(ui: &egui::Ui) -> Color32 {
    ui.visuals().hyperlink_color
}

pub(super) fn hidden(ui: &egui::Ui) -> Color32 {
    foreground(ui, 0x92a0b3, 0x536076)
}

pub(super) fn locked(ui: &egui::Ui) -> Color32 {
    foreground(ui, 0xabb4c1, 0x4c5362)
}

pub(super) fn editing(ui: &egui::Ui) -> Color32 {
    foreground(ui, 0x7cd7fc, 0x136183)
}

pub(super) fn unsaved(ui: &egui::Ui) -> Color32 {
    foreground(ui, 0xf4c97a, 0x754900)
}

pub(super) fn play(ui: &egui::Ui) -> Color32 {
    foreground(ui, 0xb2befb, 0x503b93)
}

pub(super) fn rgb_channels(ui: &egui::Ui) -> [Color32; 3] {
    [
        foreground(ui, 0xf28e8e, 0x912a36),
        foreground(ui, 0x97cf8e, 0x286b27),
        foreground(ui, 0x91bef5, 0x245d91),
    ]
}

pub(super) fn axis_text(ui: &egui::Ui, label: &str) -> egui::RichText {
    let text = egui::RichText::new(label);
    if let Some(index) = ["X", "Y", "Z"].iter().position(|axis| *axis == label) {
        text.color(rgb_channels(ui)[index])
    } else {
        text
    }
}

pub(super) fn qualify_axis_label(label: &egui::Response, property: &str, axis: &str) {
    // AccessKit derives the field name from the linked label's value.
    label.ctx.accesskit_node_builder(label.id, |node| {
        node.set_value(format!("{property} {axis}"));
    });
}

pub(super) fn axis_drag(
    ui: &mut egui::Ui,
    axis: &str,
    value: egui::DragValue<'_>,
) -> egui::Response {
    ui.horizontal(|ui| {
        let label = ui.label(axis_text(ui, axis));
        ui.add(value).labelled_by(label.id)
    })
    .inner
}

pub(super) fn configure(ctx: &egui::Context, palette: Palette) {
    let id = egui::Id::new("zeph-editor-palette");
    if ctx.data(|data| data.get_temp::<Palette>(id)) == Some(palette) {
        return;
    }
    ctx.data_mut(|data| data.insert_temp(id, palette));
    let colors = palette.colors();
    let [
        panel,
        viewport,
        chrome,
        separator,
        control,
        control_hover,
        selection,
    ] = colors.surfaces.map(rgb);
    let theme = palette.theme();
    let mut style = (*ctx.style_of(theme)).clone();
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(11.0)),
        (TextStyle::Body, FontId::proportional(13.0)),
        (TextStyle::Button, FontId::proportional(13.0)),
        (TextStyle::Heading, FontId::proportional(16.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    let mut visuals = theme.default_visuals();
    visuals.panel_fill = panel;
    visuals.window_fill = panel;
    visuals.extreme_bg_color = viewport;
    visuals.selection.bg_fill = selection;
    visuals.selection.stroke.color = rgb(colors.accent);
    visuals.hyperlink_color = rgb(colors.accent);
    visuals.override_text_color = Some(rgb(colors.text));
    visuals.weak_text_color = Some(rgb(colors.muted));
    (visuals.warn_fg_color, visuals.error_fg_color) = match theme {
        egui::Theme::Dark => (rgb(0xf4c16f), rgb(0xfba18e)),
        egui::Theme::Light => (rgb(0x754900), rgb(0x9a252e)),
    };
    visuals.widgets.noninteractive.fg_stroke.color = rgb(colors.disabled);
    visuals.widgets.noninteractive.bg_stroke.color = separator;
    visuals.widgets.noninteractive.weak_bg_fill = chrome;
    visuals.widgets.inactive.bg_fill = control;
    visuals.widgets.inactive.weak_bg_fill = control;
    visuals.widgets.hovered.bg_fill = control_hover;
    visuals.widgets.hovered.weak_bg_fill = control_hover;
    visuals.widgets.active.bg_fill = control_hover;
    visuals.widgets.active.weak_bg_fill = control_hover;
    visuals.widgets.active.bg_stroke.color = rgb(colors.accent);
    style.visuals = visuals;
    ctx.set_style_of(theme, style);
    ctx.set_theme(theme);
}
