use eframe::egui;

use super::{ChangedFile, DiffContext, Request, git};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(super) enum ChangeGroup {
    Staged,
    Unstaged,
    Conflicts,
}

impl ChangeGroup {
    fn label(self) -> &'static str {
        match self {
            Self::Staged => "Staged Changes",
            Self::Unstaged => "Unstaged Changes",
            Self::Conflicts => "Conflicts",
        }
    }

    fn contains(self, file: &ChangedFile) -> bool {
        match self {
            Self::Staged => file.staged(),
            Self::Unstaged => file.unstaged(),
            Self::Conflicts => file.conflicted(),
        }
    }

    fn status(self, file: &ChangedFile) -> &str {
        let status = file.status();
        match self {
            Self::Staged => &status[..1],
            Self::Unstaged if status != "??" => &status[1..],
            _ => status,
        }
    }
}

enum Row<'a> {
    Section(ChangeGroup, usize),
    File(Option<ChangeGroup>, &'a ChangedFile),
}

pub(super) fn list(
    ui: &mut egui::Ui,
    filter: &mut String,
    files: &[ChangedFile],
    selected: Option<&(DiffContext, ChangedFile)>,
    commit: Option<&str>,
    can_stage: bool,
) -> Option<Request> {
    if files.is_empty() && commit.is_some() {
        ui.weak("No files changed in this commit.");
        return None;
    }
    let search = ui.add(
        egui::TextEdit::singleline(filter)
            .hint_text("Filter paths")
            .desired_width(f32::INFINITY),
    );
    let term = filter.trim().to_lowercase();
    let filtered: Vec<_> = files
        .iter()
        .filter(|file| {
            term.is_empty()
                || contains(&file.path, &term)
                || file
                    .previous_path
                    .as_ref()
                    .is_some_and(|path| contains(path, &term))
        })
        .collect();
    let mut list = Vec::new();
    if commit.is_some() {
        list.extend(filtered.iter().map(|&file| Row::File(None, file)));
    } else {
        for group in [
            ChangeGroup::Staged,
            ChangeGroup::Unstaged,
            ChangeGroup::Conflicts,
        ] {
            let count = files.iter().filter(|file| group.contains(file)).count();
            if count == 0 && group == ChangeGroup::Conflicts {
                continue;
            }
            list.push(Row::Section(group, count));
            list.extend(
                filtered
                    .iter()
                    .filter(|file| group.contains(file))
                    .map(|&file| Row::File(Some(group), file)),
            );
        }
    }
    if filtered.is_empty() && !files.is_empty() {
        ui.weak("No matching files.");
    }
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(("git-files", commit))
        .max_height(ui.available_height());
    if search.changed() {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    let mut clicked = None;
    let height = ui.spacing().interact_size.y;
    scroll.show_rows(ui, height, list.len(), |ui, rows| {
        for entry in &list[rows] {
            match *entry {
                Row::Section(group, count) => {
                    let label =
                        egui::RichText::new(format!("{} ({count})", group.label())).strong();
                    ui.add_sized([ui.available_width(), height], egui::Label::new(label));
                }
                Row::File(group, file) => {
                    let active = selected.is_some_and(|(context, selection)| {
                        selection == file
                            && match context {
                                DiffContext::Changes(selected) => group == Some(*selected),
                                DiffContext::History(id) => commit == Some(id.as_str()),
                            }
                    });
                    let status = group.map_or(file.status(), |group| group.status(file));
                    let caption = format!("{status}  {}", path_label(file));
                    ui.push_id((group, &file.path), |ui| {
                        ui.horizontal(|ui| {
                            if let Some(group) = group {
                                let stage = group == ChangeGroup::Unstaged;
                                if group != ChangeGroup::Conflicts
                                    && ui
                                        .add_enabled(
                                            can_stage,
                                            egui::Button::new(if stage {
                                                "Stage"
                                            } else {
                                                "Unstage"
                                            }),
                                        )
                                        .clicked()
                                {
                                    clicked = Some(Request::Stage(file.clone(), stage));
                                }
                            }
                            if row(ui, active, caption.clone())
                                .on_hover_text(caption)
                                .clicked()
                            {
                                let context = match group {
                                    Some(group) => DiffContext::Changes(group),
                                    None => DiffContext::History(
                                        commit.expect("history file").to_owned(),
                                    ),
                                };
                                clicked = Some(Request::Diff(context, file.clone()));
                            }
                        })
                    });
                }
            }
        }
    });
    clicked
}

pub(super) fn row(ui: &mut egui::Ui, selected: bool, caption: String) -> egui::Response {
    ui.add_sized(
        [ui.available_width(), ui.spacing().interact_size.y],
        egui::Button::selectable(selected, "")
            .left_text(caption)
            .truncate(),
    )
}

fn contains(path: &[u8], term: &str) -> bool {
    String::from_utf8_lossy(path).to_lowercase().contains(term)
}

pub(super) fn path_label(file: &ChangedFile) -> String {
    let path = git::display(&file.path);
    match &file.previous_path {
        Some(previous) => format!("{} → {path}", git::display(previous)),
        None => path,
    }
}
