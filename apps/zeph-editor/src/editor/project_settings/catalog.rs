use eframe::egui;
use zeph_render::{
    CatalogDialogue, CatalogDialogueChoice, CatalogDraft, CatalogItem, CatalogQuest,
    GameplayCatalog, MAX_DIALOGUE_CHOICES, valid_gameplay_name,
};

mod references;
mod stages;

use references::{Targets, reference, reference_picker};

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
enum Section {
    #[default]
    Items,
    Quests,
    Dialogue,
}

impl Section {
    fn noun(self) -> &'static str {
        match self {
            Self::Items => "item",
            Self::Quests => "quest",
            Self::Dialogue => "dialogue",
        }
    }

    fn matching_ids(self, draft: &CatalogDraft, query: &str) -> Vec<String> {
        match self {
            Self::Items => matching_ids(
                draft
                    .items
                    .iter()
                    .map(|(id, item)| (id.as_str(), item.name.as_str(), None)),
                query,
            ),
            Self::Quests => matching_ids(
                draft
                    .quests
                    .iter()
                    .map(|(id, quest)| (id.as_str(), quest.title.as_str(), None)),
                query,
            ),
            Self::Dialogue => matching_ids(
                draft.dialogues.iter().map(|(id, line)| {
                    (id.as_str(), line.speaker.as_str(), Some(line.text.as_str()))
                }),
                query,
            ),
        }
    }

    fn name<'a>(self, draft: &'a CatalogDraft, id: &str) -> &'a str {
        match self {
            Self::Items => &draft.items[id].name,
            Self::Quests => &draft.quests[id].title,
            Self::Dialogue => &draft.dialogues[id].speaker,
        }
    }

    fn has_entries(self, draft: &CatalogDraft) -> bool {
        match self {
            Self::Items => !draft.items.is_empty(),
            Self::Quests => !draft.quests.is_empty(),
            Self::Dialogue => !draft.dialogues.is_empty(),
        }
    }

    fn has(self, draft: &CatalogDraft, id: &str) -> bool {
        match self {
            Self::Items => draft.items.contains_key(id),
            Self::Quests => draft.quests.contains_key(id),
            Self::Dialogue => draft.dialogues.contains_key(id),
        }
    }

    fn add(self, draft: &mut CatalogDraft, id: String) {
        match self {
            Self::Items => {
                draft.items.insert(id, CatalogItem::default());
            }
            Self::Quests => {
                draft.quests.insert(id, CatalogQuest::default());
            }
            Self::Dialogue => {
                draft.dialogues.insert(id, CatalogDialogue::default());
            }
        }
    }

    fn remove(self, draft: &mut CatalogDraft, id: &str) {
        match self {
            Self::Items => {
                draft.items.remove(id);
            }
            Self::Quests => {
                draft.quests.remove(id);
            }
            Self::Dialogue => {
                draft.dialogues.remove(id);
            }
        }
    }
}

fn matching_ids<'a>(
    entries: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>,
    query: &str,
) -> Vec<String> {
    let query = query.to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    entries
        .filter(|&(id, label, text)| matches_terms(id, label, text, &terms))
        .map(|(id, _, _)| id.to_owned())
        .collect()
}

fn matches_terms(id: &str, label: &str, text: Option<&str>, terms: &[&str]) -> bool {
    if terms.iter().all(|term| id.contains(term)) {
        return true;
    }
    let label = label.to_lowercase();
    let mut remaining = terms
        .iter()
        .filter(|term| !id.contains(**term) && !label.contains(**term));
    let Some(first) = remaining.next() else {
        return true;
    };
    text.is_some_and(|text| {
        let text = text.to_lowercase();
        text.contains(*first) && remaining.all(|term| text.contains(*term))
    })
}

struct Draft {
    base: GameplayCatalog,
    value: CatalogDraft,
}

impl Draft {
    fn changed(&self) -> bool {
        self.base.items() != &self.value.items
            || self.base.quests() != &self.value.quests
            || self.base.dialogues() != &self.value.dialogues
    }
}

#[derive(Default)]
pub(super) struct Panel {
    section: Section,
    draft: Option<Draft>,
    selected: Option<String>,
    query: String,
    matching_ids: Option<Vec<String>>,
    new_id: String,
    error: Option<String>,
}

impl Panel {
    pub(super) fn reload(&mut self, catalog: &GameplayCatalog) {
        let value = catalog.draft();
        if self
            .selected
            .as_ref()
            .is_some_and(|id| !self.section.has(&value, id))
        {
            self.selected = None;
        }
        self.draft = Some(Draft {
            base: catalog.clone(),
            value,
        });
        self.matching_ids = None;
        self.error = None;
    }

    pub(super) fn report_error(&mut self, message: String) {
        self.error = Some(message);
    }

    fn synchronize(&mut self, catalog: &GameplayCatalog) -> bool {
        let Some(draft) = &self.draft else {
            self.reload(catalog);
            return false;
        };
        if &draft.base == catalog {
            return false;
        }
        if draft.changed() {
            return true;
        }
        self.reload(catalog);
        false
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &GameplayCatalog,
        editable: bool,
    ) -> Option<GameplayCatalog> {
        let stale = self.synchronize(catalog);
        let section = self.section;
        ui.horizontal_wrapped(|ui| {
            for (choice, label) in [
                (Section::Items, "Items"),
                (Section::Quests, "Quests"),
                (Section::Dialogue, "Dialogue"),
            ] {
                ui.selectable_value(&mut self.section, choice, label);
            }
        });
        if self.section != section {
            self.selected = None;
            self.new_id.clear();
            self.matching_ids = None;
        }
        if !editable {
            ui.weak("Stop Play or finish the active edit to change the catalog.");
        }
        if stale {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "The committed catalog changed while this draft was open.",
            );
            if ui.button("Reload catalog and discard draft").clicked() {
                self.reload(catalog);
                self.new_id.clear();
                return None;
            }
        }
        let draft = self.draft.as_mut().expect("synchronized catalog draft");
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text(if self.section == Section::Dialogue {
                    "Search dialogue text, speakers or IDs"
                } else {
                    "Search catalog names or IDs"
                })
                .desired_width(ui.available_width())
                .char_limit(128),
        );
        if search.changed() {
            self.matching_ids = None;
        }
        let matches = self
            .matching_ids
            .get_or_insert_with(|| self.section.matching_ids(&draft.value, &self.query));
        if matches.is_empty() {
            ui.weak(if self.section.has_entries(&draft.value) {
                "No matching entries"
            } else {
                "No entries yet"
            });
        }
        let row_height = ui.spacing().interact_size.y;
        let mut rows = egui::ScrollArea::vertical()
            .id_salt(("catalog-entries", self.section))
            .max_height(128.0);
        if search.changed() {
            rows = rows.vertical_scroll_offset(0.0);
        }
        rows.show_rows(ui, row_height, matches.len(), |ui, range| {
            for id in &matches[range] {
                let text = choice_label(id, self.section.name(&draft.value, id));
                let active = self.selected.as_deref() == Some(id.as_str());
                if ui
                    .push_id(id, |ui| {
                        ui.add(egui::Button::selectable(active, &text).truncate())
                    })
                    .inner
                    .on_hover_text(text)
                    .clicked()
                {
                    self.selected = Some(id.clone());
                }
            }
        });

        ui.separator();
        ui.add_enabled_ui(editable && !stale, |ui| {
            let label = ui.label("New entry ID");
            ui.add(egui::TextEdit::singleline(&mut self.new_id)
                .desired_width(ui.available_width())
                .hint_text("Stable ID"))
                .labelled_by(label.id);
            let id = self.new_id.trim();
            let duplicate = self.section.has(&draft.value, id);
            let valid = valid_gameplay_name(id.as_bytes());
            if !id.is_empty() && (!valid || duplicate) {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    if duplicate {
                        "This ID already exists."
                    } else {
                        "Start with a lowercase letter. Use up to 64 lowercase letters, digits, hyphens or underscores."
                    },
                );
            }
            if ui
                .add_enabled(valid && !duplicate, egui::Button::new(format!("Add {}", self.section.noun())))
                .clicked()
            {
                let id = id.to_owned();
                self.section.add(&mut draft.value, id.clone());
                self.selected = Some(id);
                self.matching_ids = None;
                self.new_id.clear();
                self.error = None;
            }
        });

        if let Some(id) = &self.selected {
            ui.separator();
            let mut remove = false;
            let changed = ui
                .push_id((self.section, id), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.monospace(id);
                        remove = ui
                            .add_enabled(
                                editable && !stale,
                                egui::Button::new(format!("Delete {}", self.section.noun())),
                            )
                            .clicked();
                    });
                    ui.add_enabled_ui(editable && !stale, |ui| {
                        self.section.edit(ui, &mut draft.value, id)
                    })
                    .inner
                })
                .inner;
            if changed {
                self.matching_ids = None;
            }
            if remove {
                self.section.remove(&mut draft.value, id);
                self.selected = None;
                self.matching_ids = None;
                self.error = None;
            }
        }

        ui.separator();
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let can_apply = editable && !stale && draft.changed();
        let (apply, revert) = ui
            .horizontal_wrapped(|ui| {
                (
                    ui.add_enabled(can_apply, egui::Button::new("Apply catalog"))
                        .clicked(),
                    ui.add_enabled(can_apply, egui::Button::new("Revert draft"))
                        .clicked(),
                )
            })
            .inner;
        if revert {
            self.reload(catalog);
            self.new_id.clear();
        } else if apply {
            match GameplayCatalog::try_from(draft.value.clone()) {
                Ok(catalog) => return Some(catalog),
                Err(error) => {
                    self.report_error(format!("{error:#}"));
                    ui.ctx().request_repaint();
                }
            }
        }
        None
    }
}

impl Section {
    fn edit(self, ui: &mut egui::Ui, draft: &mut CatalogDraft, id: &str) -> bool {
        match self {
            Self::Items => {
                let item = draft.items.get_mut(id).expect("selected catalog item");
                let changed = text(ui, "Name", &mut item.name, false);
                text(ui, "Description", &mut item.description, true);
                changed
            }
            Self::Quests => {
                let quest = draft.quests.get_mut(id).expect("selected catalog quest");
                let items = Targets::Items(&draft.items);
                let changed = text(ui, "Title", &mut quest.title, false);
                text(ui, "Objective", &mut quest.objective, true);
                reference(ui, "Required item", &mut quest.required_item, items);
                reference(
                    ui,
                    "Dialogue",
                    &mut quest.dialogue,
                    Targets::Dialogue(&draft.dialogues),
                );
                stages::edit(ui, &mut quest.stages, items);
                changed
            }
            Self::Dialogue => {
                let line = draft
                    .dialogues
                    .get_mut(id)
                    .expect("selected catalog dialogue");
                let speaker_changed = text(ui, "Speaker", &mut line.speaker, false);
                let text_changed = text(ui, "Text", &mut line.text, true);
                let mut next = line.next.clone();
                let mut choices = line.choices.clone();
                let targets = Targets::Dialogue(&draft.dialogues);
                reference(ui, "Next dialogue", &mut next, targets);
                edit_choices(ui, &mut choices, targets);
                let line = draft
                    .dialogues
                    .get_mut(id)
                    .expect("selected catalog dialogue");
                line.next = next;
                line.choices = choices;
                speaker_changed || text_changed
            }
        }
    }
}

fn text(ui: &mut egui::Ui, label: &str, value: &mut String, multiline: bool) -> bool {
    let label = ui.label(label);
    let edit = if multiline {
        egui::TextEdit::multiline(value).desired_rows(2)
    } else {
        egui::TextEdit::singleline(value)
    };
    ui.add(edit.desired_width(ui.available_width()))
        .labelled_by(label.id)
        .changed()
}

fn choice_label(id: &str, name: &str) -> String {
    if name.trim().is_empty() {
        id.to_owned()
    } else {
        format!("{name} ({id})")
    }
}

fn edit_choices(ui: &mut egui::Ui, choices: &mut Vec<CatalogDialogueChoice>, targets: Targets<'_>) {
    ui.separator();
    ui.label("Dialogue choices");
    let count = choices.len();
    let mut action = None;
    for (index, choice) in choices.iter_mut().enumerate() {
        ui.push_id(("dialogue-choice", index), |ui| {
            ui.group(|ui| {
                text(ui, "Choice ID", &mut choice.id, false);
                text(ui, "Choice label", &mut choice.label, false);
                let mut target = (!choice.next.is_empty()).then(|| choice.next.clone());
                reference_picker(ui, "Destination", &mut target, targets, false);
                choice.next = target.unwrap_or_default();
                if let Some(edit) = entry_controls(ui, index, count, "Remove choice") {
                    action = Some(edit);
                }
            });
        });
    }
    if let Some(edit) = action {
        edit.apply(choices);
    }
    if ui
        .add_enabled(
            choices.len() < MAX_DIALOGUE_CHOICES,
            egui::Button::new("Add choice"),
        )
        .clicked()
    {
        let id = fresh_entry_id("choice", choices.iter().map(|choice| choice.id.as_str()));
        choices.push(CatalogDialogueChoice {
            id,
            label: String::new(),
            next: String::new(),
        });
    }
}

enum EntryEdit {
    Move(usize, usize),
    Delete(usize),
}

impl EntryEdit {
    fn apply<T>(self, entries: &mut Vec<T>) {
        match self {
            Self::Move(from, to) => entries.swap(from, to),
            Self::Delete(index) => {
                entries.remove(index);
            }
        }
    }
}

fn entry_controls(
    ui: &mut egui::Ui,
    index: usize,
    count: usize,
    remove: &str,
) -> Option<EntryEdit> {
    ui.horizontal_wrapped(|ui| {
        let up = ui
            .add_enabled(index > 0, egui::Button::new("Move up"))
            .clicked();
        let down = ui
            .add_enabled(index + 1 < count, egui::Button::new("Move down"))
            .clicked();
        let delete = ui.button(remove).clicked();
        if up {
            Some(EntryEdit::Move(index, index - 1))
        } else if down {
            Some(EntryEdit::Move(index, index + 1))
        } else if delete {
            Some(EntryEdit::Delete(index))
        } else {
            None
        }
    })
    .inner
}

fn fresh_entry_id<'a>(prefix: &str, ids: impl Iterator<Item = &'a str> + Clone) -> String {
    (1..)
        .map(|number| format!("{prefix}-{number}"))
        .find(|id| ids.clone().all(|existing| existing != id))
        .expect("available catalog entry ID")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_dialogue_search_combines_id_speaker_and_body_terms() {
        let mut draft = CatalogDraft::default();
        for (id, speaker, text) in [
            (
                "depot-intro",
                "Élodie",
                "The breaker is under the north stairs.",
            ),
            ("depot-exit", "Élodie", "Check the southern door."),
            ("tower-intro", "Jordan", "Inspect the north breaker."),
        ] {
            draft.dialogues.insert(
                id.into(),
                CatalogDialogue {
                    speaker: speaker.into(),
                    text: text.into(),
                    ..Default::default()
                },
            );
        }
        assert_eq!(
            Section::Dialogue.matching_ids(&draft, "DEPOT ÉLODIE stairs"),
            ["depot-intro"]
        );
        assert_eq!(
            Section::Dialogue.matching_ids(&draft, "BReaker"),
            ["depot-intro", "tower-intro"]
        );
        assert!(
            Section::Dialogue
                .matching_ids(&draft, "depot Jordan")
                .is_empty()
        );
        draft.dialogues.get_mut("depot-exit").unwrap().text = "Inspect stairs.".into();
        assert_eq!(
            Section::Dialogue.matching_ids(&draft, "élodie stairs"),
            ["depot-exit", "depot-intro"]
        );
    }

    #[test]
    fn stale_catalog_draft_requires_an_explicit_reload() -> anyhow::Result<()> {
        let empty = GameplayCatalog::default();
        let mut panel = Panel::default();
        assert!(!panel.synchronize(&empty));
        let draft = &mut panel.draft.as_mut().unwrap().value;
        draft.quests.insert(
            "delivery".into(),
            CatalogQuest {
                required_item: Some("missing".into()),
                ..Default::default()
            },
        );
        assert!(!panel.synchronize(&empty));
        let mut other = empty.draft();
        other.items.insert("coin".into(), CatalogItem::default());
        let updated = GameplayCatalog::try_from(other)?;
        assert!(panel.synchronize(&updated));
        let draft = &panel.draft.as_ref().unwrap().value;
        assert_eq!(
            draft.quests["delivery"].required_item.as_deref(),
            Some("missing")
        );
        assert!(GameplayCatalog::try_from(draft.clone()).is_err());
        panel.reload(&updated);
        assert!(!panel.draft.as_ref().unwrap().changed());
        assert!(!panel.synchronize(&empty));
        assert!(panel.draft.unwrap().value.items.is_empty());
        Ok(())
    }
}
