use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::SpriteAnimationFrame;

use super::{InspectorAssets, atlas, property_row};
use crate::editor::assets::{AssetPicker, BrowserKind};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Source {
    #[default]
    Atlas,
    Image,
}

#[derive(Default)]
pub(super) struct Selection {
    source: Source,
    index: usize,
}

impl Selection {
    pub(super) fn new(frames: &[SpriteAnimationFrame]) -> Self {
        Self {
            source: match frames.first() {
                Some(SpriteAnimationFrame::Image { .. }) => Source::Image,
                _ => Source::Atlas,
            },
            index: 0,
        }
    }

    pub(super) fn start_clip(&mut self) {
        self.index = 0;
    }
}

#[derive(Default)]
pub(super) struct Editor {
    grid: Option<(AssetId, [u32; 2], atlas::Grid)>,
    add_image: AssetPicker,
    replace_image: AssetPicker,
}

impl Editor {
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        frames: &mut Vec<SpriteAnimationFrame>,
        selection: &mut Selection,
        assets: &InspectorAssets<'_>,
        (texture, size): (&AssetId, [u32; 2]),
    ) {
        property_row(ui, "Frame source", |ui, label| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut selection.source, Source::Atlas, "Atlas cells")
                    .labelled_by(label);
                ui.selectable_value(&mut selection.source, Source::Image, "Separate images")
                    .labelled_by(label);
            });
        });
        let selected_atlas = match frames.get(selection.index) {
            Some(SpriteAnimationFrame::Atlas(frame)) => Some(*frame),
            _ => None,
        };
        let mut preview = None;
        let next = match selection.source {
            Source::Atlas => {
                preview = atlas_texture(ui, assets, texture);
                let grid = self
                    .grid
                    .get_or_insert_with(|| (texture.clone(), size, atlas::Grid::new(size)));
                if grid.0 != *texture || grid.1 != size {
                    *grid = (texture.clone(), size, atlas::Grid::new(size));
                }
                add_atlas_frame(ui, &mut grid.2, size, preview, selected_atlas)
            }
            Source::Image => self.add_image_frame(ui, assets),
        };
        if let Some(frame) = next {
            selection.index = frames.len();
            frames.push(frame);
        }
        let Some(frame) = selected_frame(ui, frames, &mut selection.index) else {
            return;
        };
        match frame {
            SpriteAnimationFrame::Atlas(frame) => {
                atlas_rectangle(ui, frame, size);
                if atlas::frame_fits(*frame, size) {
                    if selection.source == Source::Image {
                        preview = atlas_texture(ui, assets, texture);
                    }
                    if let Some(preview) = preview {
                        ui.label("Frame preview");
                        atlas::preview(ui, preview, size, *frame);
                    }
                }
            }
            SpriteAnimationFrame::Image { texture } => {
                property_row(ui, "Frame texture", |ui, label| {
                    if let Some(replacement) = image_field(
                        ui,
                        assets,
                        &mut self.replace_image,
                        Some(texture),
                        Some(label),
                    ) {
                        *texture = replacement;
                    }
                });
                if let Some(browser) = assets.previews {
                    ui.label("Frame preview");
                    let preview =
                        browser.visual_thumbnail(ui, Some(texture), Some(BrowserKind::Texture));
                    if let Some(replacement) = browser.drop_texture_on(ui, &preview) {
                        *texture = replacement;
                    }
                }
            }
        }
    }

    fn add_image_frame(
        &mut self,
        ui: &mut egui::Ui,
        assets: &InspectorAssets<'_>,
    ) -> Option<SpriteAnimationFrame> {
        ui.weak(if cfg!(windows) {
            "Extract your PNGs. In Assets, drop them or choose Import files, then add frames in playback order."
        } else {
            "Extract your PNGs and drop them into Assets, then add frames in playback order."
        });
        image_field(ui, assets, &mut self.add_image, None, None)
            .map(|texture| SpriteAnimationFrame::Image { texture })
    }
}

fn atlas_texture(
    ui: &mut egui::Ui,
    assets: &InspectorAssets<'_>,
    texture: &AssetId,
) -> Option<egui::TextureId> {
    match assets.previews?.texture_atlas(ui, texture) {
        Ok(Some(preview)) => Some(preview),
        Ok(None) => {
            ui.weak("Loading atlas preview…");
            None
        }
        Err(message) => {
            ui.weak(message);
            None
        }
    }
}

fn add_atlas_frame(
    ui: &mut egui::Ui,
    grid: &mut atlas::Grid,
    size: [u32; 2],
    texture: Option<egui::TextureId>,
    selected: Option<[u32; 4]>,
) -> Option<SpriteAnimationFrame> {
    grid.fields(ui, size);
    let picked = texture.and_then(|texture| {
        ui.weak("Click atlas cells in playback order.");
        atlas::pick_frame(ui, texture, size, grid, selected)
    });
    let rectangle = ui
        .button("Add rectangle")
        .clicked()
        .then(|| grid.first_frame(size));
    picked.or(rectangle).map(SpriteAnimationFrame::Atlas)
}

fn selected_frame<'a>(
    ui: &mut egui::Ui,
    frames: &'a mut Vec<SpriteAnimationFrame>,
    selected: &mut usize,
) -> Option<&'a mut SpriteAnimationFrame> {
    if frames.is_empty() {
        return None;
    }
    property_row(ui, "Frame order", |ui, label| {
        egui::ComboBox::from_id_salt("frames")
            .selected_text(format!("Frame {} of {}", *selected + 1, frames.len()))
            .show_ui(ui, |ui| {
                for (index, frame) in frames.iter().enumerate() {
                    let name = match frame {
                        SpriteAnimationFrame::Atlas([x, y, w, h]) => {
                            format!("{}  ({x}, {y})  {w} × {h}", index + 1)
                        }
                        SpriteAnimationFrame::Image { texture } => {
                            format!("{}  {texture}", index + 1)
                        }
                    };
                    ui.selectable_value(selected, index, name);
                }
            })
            .response
            .labelled_by(label);
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(*selected > 0, egui::Button::new("Earlier frame"))
            .clicked()
        {
            frames.swap(*selected - 1, *selected);
            *selected -= 1;
        }
        if ui
            .add_enabled(
                *selected + 1 < frames.len(),
                egui::Button::new("Later frame"),
            )
            .clicked()
        {
            frames.swap(*selected, *selected + 1);
            *selected += 1;
        }
        if ui.button("Remove frame").clicked() {
            frames.remove(*selected);
            *selected = (*selected).min(frames.len().saturating_sub(1));
        }
    });
    frames.get_mut(*selected)
}

fn atlas_rectangle(ui: &mut egui::Ui, [x, y, w, h]: &mut [u32; 4], size: [u32; 2]) {
    property_row(ui, "Frame rectangle", |ui, label| {
        ui.horizontal_wrapped(|ui| {
            for (title, value, range) in [("X ", x, 0..=size[0] - 1), ("Y ", y, 0..=size[1] - 1)] {
                ui.add(
                    egui::DragValue::new(value)
                        .prefix(title)
                        .suffix(" px")
                        .range(range),
                )
                .labelled_by(label);
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (title, value, range) in [("W ", w, 1..=size[0]), ("H ", h, 1..=size[1])] {
                ui.add(
                    egui::DragValue::new(value)
                        .prefix(title)
                        .suffix(" px")
                        .range(range),
                )
                .labelled_by(label);
            }
        });
    });
}

fn image_field(
    ui: &mut egui::Ui,
    assets: &InspectorAssets<'_>,
    picker: &mut AssetPicker,
    current: Option<&AssetId>,
    label: Option<egui::Id>,
) -> Option<AssetId> {
    let Some(catalog) = assets.textures else {
        ui.weak(current.map_or("The cooked texture list is unavailable.", AssetId::as_str));
        return None;
    };
    let menu = egui::ComboBox::from_id_salt(("sprite-frame-texture", current.is_some()))
        .selected_text(current.map_or("Add image frame", AssetId::as_str))
        .width(ui.available_width())
        .truncate()
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            ui.set_min_width(220.0);
            picker.choose(ui, catalog, current, "cooked textures")
        });
    let mut field = menu.response;
    if let Some(label) = label {
        field = field.labelled_by(label);
    }
    let field = field.on_hover_ui(|ui| {
        if let Some(texture) = current {
            ui.label(texture.as_str());
        }
        ui.label("Choose or drop a cooked texture from Assets");
    });
    menu.inner.flatten().or_else(|| {
        AssetPicker::drop_on(ui, &field, assets.project_root, |drop| {
            drop.kind == BrowserKind::Texture && catalog.binary_search(&drop.id).is_ok()
        })
    })
}
