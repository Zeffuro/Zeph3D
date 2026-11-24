use eframe::egui;
use zeph_render::{
    Entity, LightingView, LocalLight, MAX_LOCAL_LIGHTS, MAX_LOCAL_SHADOW_FACES, SpotCone,
    editing::EditCommand,
};

use super::{Editor, edit_color, number, scene};

impl Editor {
    pub(in crate::editor) fn local_light_settings(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = scene(&self.session, &self.selected) else {
            return;
        };
        let Some(current) = scene.local_lights() else {
            return;
        };
        let entities = scene.entities().map(|scene| scene.entities.as_slice());
        let revision = self.session.revision();
        let draft = self
            .local_light_draft
            .value(&self.selected, revision, || current.to_vec());
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let current_preview = self.lighting_preview;
        let mut preview = None;
        let mut apply = None;
        egui::CollapsingHeader::new("Local lights")
            .default_open(true)
            .show(ui, |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    for (label, view) in [
                        ("Preview local lights only", LightingView::LocalLights),
                        (
                            "Preview local shadow visibility",
                            LightingView::LocalShadows,
                        ),
                    ] {
                        let mut enabled = current_preview == Some(view);
                        if ui.checkbox(&mut enabled, label).changed() {
                            preview = Some((view, enabled));
                        }
                    }
                    edit_lights(ui, draft, entities);
                    let faces = draft
                        .iter()
                        .map(LocalLight::shadow_face_count)
                        .sum::<usize>();
                    if faces != 0 {
                        ui.label(format!("Shadow tiles {faces}/{MAX_LOCAL_SHADOW_FACES}"))
                            .on_hover_text(
                                "An enabled point light uses six tiles and a spot light uses one",
                            );
                    }
                    ui.horizontal_wrapped(|ui| {
                        let changed = draft.as_slice() != current;
                        if ui
                            .add_enabled(
                                changed && faces <= MAX_LOCAL_SHADOW_FACES,
                                egui::Button::new("Apply lights"),
                            )
                            .clicked()
                        {
                            apply = Some(draft.clone());
                        }
                        if ui
                            .add_enabled(changed, egui::Button::new("Revert changes"))
                            .clicked()
                        {
                            *draft = current.to_vec();
                        }
                    });
                });
            });
        if let Some((view, enabled)) = preview
            && let Err(error) = self.set_lighting_preview(view, enabled)
        {
            self.error = Some(format!("{error:#}"));
        }
        if let Some(lights) = apply {
            self.execute(EditCommand::SetLocalLights {
                scene: self.selected.clone(),
                lights,
            });
        }
    }
}

fn edit_lights(ui: &mut egui::Ui, lights: &mut Vec<LocalLight>, entities: Option<&[Entity]>) {
    let mut remove = None;
    for (index, light) in lights.iter_mut().enumerate() {
        let label = if light.name.trim().is_empty() {
            "Unnamed light"
        } else {
            &light.name
        };
        egui::CollapsingHeader::new(label)
            .id_salt(("local-light", index))
            .show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut light.name);
                ui.checkbox(&mut light.enabled, "Enabled");
                ui.checkbox(&mut light.casts_shadows, "Cast shadows");
                let mut spot = light.spot.is_some();
                ui.horizontal(|ui| {
                    ui.label("Type");
                    ui.selectable_value(&mut spot, false, "Point");
                    ui.selectable_value(&mut spot, true, "Spot");
                });
                if spot {
                    light.spot.get_or_insert(SpotCone {
                        direction: [0.0, -1.0, 0.0],
                        inner_degrees: 15.0,
                        outer_degrees: 30.0,
                    });
                } else {
                    light.spot = None;
                }
                if let Some(entities) = entities {
                    edit_attachment(ui, &mut light.attached_to, entities);
                }
                let attached = light.attached_to.is_some();
                let position_label = if attached {
                    "Local position"
                } else {
                    "World position"
                };
                vector(ui, position_label, &mut light.position);
                edit_color(ui, &mut light.color);
                number(ui, "Intensity", &mut light.intensity, 0.0..=10_000.0, 0.25);
                number(ui, "Range", &mut light.range, 0.01..=10_000.0, 0.05);
                if let Some(spot) = &mut light.spot {
                    let direction_label = if attached {
                        "Local direction"
                    } else {
                        "World direction"
                    };
                    vector(ui, direction_label, &mut spot.direction);
                    number(
                        ui,
                        "Inner angle (°)",
                        &mut spot.inner_degrees,
                        0.0..=90.0,
                        0.25,
                    );
                    number(
                        ui,
                        "Outer angle (°)",
                        &mut spot.outer_degrees,
                        0.0..=90.0,
                        0.25,
                    );
                }
                if ui.small_button("Remove light").clicked() {
                    remove = Some(index);
                }
            });
    }
    if let Some(index) = remove {
        lights.remove(index);
    }
    if ui
        .add_enabled(
            lights.len() < MAX_LOCAL_LIGHTS,
            egui::Button::new("Add light"),
        )
        .clicked()
        && let Some(name) = (1..=MAX_LOCAL_LIGHTS)
            .map(|number| format!("Light {number}"))
            .find(|name| lights.iter().all(|light| &light.name != name))
    {
        lights.push(LocalLight {
            name,
            attached_to: None,
            position: [0.0, 2.0, 0.0],
            color: [1.0; 3],
            intensity: 10.0,
            range: 4.0,
            enabled: true,
            casts_shadows: false,
            spot: None,
        });
    }
}

fn edit_attachment(ui: &mut egui::Ui, attached_to: &mut Option<String>, entities: &[Entity]) {
    let active = attached_to.as_deref();
    let label = match active {
        Some(id) => entities
            .iter()
            .find(|entity| entity.id == id)
            .map_or_else(|| format!("Missing entity · {id}"), entity_label),
        None => "World".into(),
    };
    ui.label("Attachment");
    let enabled = ui.is_enabled();
    let selection = egui::ComboBox::from_id_salt("local-light-attachment")
        .selected_text(&label)
        .truncate()
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            if !enabled {
                ui.close();
                return active;
            }
            choose_attachment(ui, active, entities)
        });
    selection.response.on_hover_text(format!(
        "{label}\nChanging the attachment keeps the position and direction values."
    ));
    if let Some(id) = selection.inner
        && id != active
    {
        *attached_to = id.map(str::to_owned);
    }
}

fn choose_attachment<'a>(
    ui: &mut egui::Ui,
    active: Option<&'a str>,
    entities: &'a [Entity],
) -> Option<&'a str> {
    if ui.selectable_label(active.is_none(), "World").clicked() {
        ui.close();
        return None;
    }
    let query_id = ui.make_persistent_id("query");
    let mut query = ui
        .data(|data| data.get_temp::<String>(query_id))
        .unwrap_or_default();
    let query_changed = ui
        .add(
            egui::TextEdit::singleline(&mut query)
                .hint_text("Search scene entities")
                .char_limit(128),
        )
        .changed();
    if query_changed {
        ui.data_mut(|data| data.insert_temp(query_id, query.clone()));
    }
    let query = query.trim().to_ascii_lowercase();
    let candidates: Vec<_> = entities
        .iter()
        .filter(|entity| {
            query.is_empty()
                || entity.id.to_ascii_lowercase().contains(&query)
                || entity.name.to_ascii_lowercase().contains(&query)
        })
        .collect();
    if candidates.is_empty() {
        ui.weak("No matching scene entities");
        return active;
    }
    let row_height = ui.spacing().interact_size.y;
    let mut rows = egui::ScrollArea::vertical()
        .max_height(180.0)
        .animated(false);
    if query_changed {
        rows = rows.vertical_scroll_offset(0.0);
    }
    let mut selected = active;
    rows.show_rows(ui, row_height, candidates.len(), |ui, visible| {
        for entity in &candidates[visible] {
            let id = entity.id.as_str();
            let label = entity_label(entity);
            if ui
                .add_sized(
                    [ui.available_width(), row_height],
                    egui::Button::selectable(active == Some(id), &label).truncate(),
                )
                .on_hover_text(&label)
                .clicked()
            {
                ui.close();
                selected = Some(id);
            }
        }
    });
    selected
}

fn entity_label(entity: &Entity) -> String {
    format!("{} · {}", entity.name, entity.id)
}

fn vector(ui: &mut egui::Ui, label: &str, values: &mut [f32; 3]) {
    ui.label(label);
    ui.horizontal_wrapped(|ui| {
        for (axis, value) in ["X ", "Y ", "Z "].into_iter().zip(values) {
            ui.add(
                egui::DragValue::new(value)
                    .prefix(axis)
                    .speed(0.02)
                    .range(-10_000.0..=10_000.0),
            );
        }
    });
}
