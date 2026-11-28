use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::Project;
use zeph_ui::{Image, ImageAlpha, ImageFit, NineSlice, Node, Widget};

use crate::editor::{assets::AssetBrowser, workbench_inspector::property_row};

use super::{AssetPicker, inspector::WidgetInputs};

pub(super) fn controls(
    ui: &mut egui::Ui,
    node: &mut Node,
    project: &Project,
    picker: &mut AssetPicker,
    assets: &AssetBrowser,
    inputs: &mut WidgetInputs<'_>,
) {
    if node.kind == Widget::Panel {
        property_row(ui, "Background image", |ui, row| {
            if node.image.is_some() {
                if ui.button("Remove").labelled_by(row).clicked() {
                    node.image = None;
                }
            } else {
                let menu = ui.menu_button("Add image", |ui| {
                    picker.choose(ui, assets.textures(), None, "textures")
                });
                let field = menu
                    .response
                    .labelled_by(row)
                    .on_hover_text("Choose or drop a texture from Assets");
                let texture = menu
                    .inner
                    .flatten()
                    .or_else(|| assets.drop_texture_on(ui, &field));
                if let Some(texture) = texture {
                    node.image = Some(Box::new(Image {
                        texture,
                        fit: ImageFit::Stretch,
                        alpha: ImageAlpha::Cutout,
                    }));
                }
            }
        });
    }
    let Some(image) = node.image.as_mut() else {
        return;
    };
    property_row(ui, "Texture", |ui, row| {
        let menu = egui::ComboBox::from_id_salt("ui-image-texture")
            .selected_text(image.texture.as_str())
            .truncate()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                picker.choose(ui, assets.textures(), Some(&image.texture), "textures")
            });
        let field = menu
            .response
            .labelled_by(row)
            .on_hover_text("Choose or drop a texture from Assets");
        let texture = menu
            .inner
            .flatten()
            .or_else(|| assets.drop_texture_on(ui, &field));
        if let Some(texture) = texture.filter(|id| id != &image.texture) {
            replace_texture(image, texture, project, assets);
        }
    });
    let dimensions = project.texture_dimensions(&image.texture);
    property_row(ui, "Fit", |ui, _| {
        ui.horizontal_wrapped(|ui| {
            for (fit, label) in [
                (ImageFit::Contain, "Contain"),
                (ImageFit::Cover, "Cover"),
                (ImageFit::Stretch, "Stretch"),
            ] {
                ui.selectable_value(&mut image.fit, fit, label);
            }
            if ui
                .selectable_label(matches!(image.fit, ImageFit::NineSlice(_)), "Nine-slice")
                .clicked()
                && !matches!(image.fit, ImageFit::NineSlice(_))
            {
                image.fit = ImageFit::NineSlice(NineSlice {
                    margins: default_margins(dimensions),
                    ..NineSlice::default()
                });
            }
        })
    });
    if let ImageFit::NineSlice(slice) = &mut image.fit {
        property_row(ui, "Slice margins", |ui, _| {
            ui.horizontal_wrapped(|ui| {
                for (index, label) in ["Left ", "Top ", "Right ", "Bottom "]
                    .into_iter()
                    .enumerate()
                {
                    let opposite = u32::from(slice.margins[(index + 2) % 4]);
                    let max = dimensions.map_or(u16::MAX, |size| {
                        size[index % 2]
                            .saturating_sub(opposite + 1)
                            .min(u32::from(u16::MAX)) as u16
                    });
                    inputs.number(
                        ui,
                        egui::DragValue::new(&mut slice.margins[index])
                            .range(0..=max)
                            .prefix(label)
                            .suffix(" px"),
                    );
                }
            })
        });
        property_row(ui, "Draw center", |ui, row| {
            ui.checkbox(&mut slice.draw_center, "").labelled_by(row);
        });
    }
    property_row(ui, "Transparency", |ui, _| {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut image.alpha, ImageAlpha::Cutout, "Cutout");
            ui.selectable_value(&mut image.alpha, ImageAlpha::Blend, "Alpha Blend");
        })
    });
}

fn replace_texture(image: &mut Image, texture: AssetId, project: &Project, assets: &AssetBrowser) {
    if let ImageFit::NineSlice(slice) = &mut image.fit {
        let [left, top, right, bottom] = slice.margins.map(u32::from);
        let size = project
            .texture_dimensions(&texture)
            .or_else(|| assets.texture_dimensions(&texture));
        if let Some([width, height]) = size
            && (left + right >= width || top + bottom >= height)
        {
            slice.margins = default_margins(size);
        }
    }
    image.texture = texture;
}

fn default_margins(dimensions: Option<[u32; 2]>) -> [u16; 4] {
    let [x, y] = dimensions
        .unwrap_or([1, 1])
        .map(|size| (size.saturating_sub(1) / 4).min(16) as u16);
    [x, y, x, y]
}
