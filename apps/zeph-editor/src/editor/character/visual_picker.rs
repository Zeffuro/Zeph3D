use anyhow::Result;
use eframe::egui;
use zeph_render::Entity;

pub(super) fn choose<'a>(
    ui: &mut egui::Ui,
    label: &str,
    hint: &str,
    empty: &str,
    choices: impl FnOnce() -> Result<Vec<&'a Entity>>,
) -> Option<&'a Entity> {
    let response = ui.button(label).on_hover_text(hint);
    let popup = egui::Popup::default_response_id(&response);
    if !response.enabled() {
        egui::Popup::close_id(ui.ctx(), popup);
        return None;
    }
    if !response.clicked() && !egui::Popup::is_id_open(ui.ctx(), popup) {
        return None;
    }
    let choices = choices();
    if response.clicked()
        && let Ok(rows) = &choices
        && let [only] = rows.as_slice()
    {
        egui::Popup::close_id(ui.ctx(), popup);
        return Some(*only);
    }
    let mut selected = None;
    egui::Popup::menu(&response).show(|ui| match choices {
        Ok(rows) if rows.is_empty() => {
            ui.label(empty);
        }
        Ok(rows) => {
            ui.strong("Choose a visual");
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .show(ui, |ui| {
                    for entity in rows {
                        let label = if entity.name.is_empty() {
                            &entity.id
                        } else {
                            &entity.name
                        };
                        if ui
                            .push_id(&entity.id, |ui| {
                                ui.button(label).on_hover_text(&entity.id).clicked()
                            })
                            .inner
                        {
                            selected = Some(entity);
                            ui.close();
                        }
                    }
                });
        }
        Err(error) => {
            ui.label(format!("{error:#}"));
        }
    });
    selected
}
