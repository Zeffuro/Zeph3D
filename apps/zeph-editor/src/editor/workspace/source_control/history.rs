use eframe::egui;

use super::{
    CommitDetails, files,
    git::{Commit, HISTORY_LIMIT},
};

pub(super) fn list(
    ui: &mut egui::Ui,
    commits: &[Commit],
    selected: Option<&str>,
    filter: &mut String,
) -> Option<String> {
    if commits.is_empty() {
        ui.weak("No commits yet.");
        return None;
    }
    let search = ui.add(
        egui::TextEdit::singleline(filter)
            .hint_text("Filter commits by summary, author, or hash")
            .desired_width(f32::INFINITY),
    );
    let filter = filter.to_lowercase();
    let matching = commits
        .iter()
        .filter(|commit| matches_filter(commit, &filter))
        .collect::<Vec<_>>();
    if matching.is_empty() {
        ui.weak("No matching commits.");
        return None;
    }
    if commits.len() == HISTORY_LIMIT {
        ui.weak(format!(
            "Showing the latest {HISTORY_LIMIT} commits from HEAD."
        ));
    }
    let height = ui.spacing().interact_size.y;
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("git-history")
        .max_height(if selected.is_some() {
            (ui.available_height() * 0.30).max(height)
        } else {
            ui.available_height()
        });
    if search.changed() {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    let mut clicked = None;
    scroll.show_rows(ui, height, matching.len(), |ui, rows| {
        for commit in &matching[rows] {
            let active = selected == Some(commit.id.as_str());
            let caption = format!("{}  {}", commit.short_id, commit.subject);
            if ui
                .push_id(&commit.id, |ui| files::row(ui, active, caption))
                .inner
                .on_hover_ui(|ui| {
                    ui.strong(&commit.subject);
                    ui.label(format!("{} ({})", commit.author, commit.date));
                    ui.monospace(&commit.id);
                })
                .clicked()
                && !active
            {
                clicked = Some(commit.id.clone());
            }
        }
    });
    clicked
}

pub(super) fn details(ui: &mut egui::Ui, commit: &Commit, details: &CommitDetails) {
    ui.separator();
    ui.strong(&commit.subject);
    ui.weak(format!("{} ({})", commit.author, commit.date));
    ui.horizontal(|ui| {
        ui.monospace(&commit.short_id).on_hover_text(&commit.id);
        if ui.button("Copy hash").clicked() {
            ui.ctx().copy_text(commit.id.clone());
        }
    });
    if !details.body.is_empty() || details.body_truncated {
        egui::ScrollArea::vertical()
            .id_salt(("git-message", &commit.id))
            .max_height((ui.available_height() * 0.30).clamp(23.0, 96.0))
            .show(ui, |ui| {
                ui.add(egui::Label::new(&details.body).selectable(true));
                if details.body_truncated {
                    ui.weak("Description limited to 16 KiB.");
                }
            });
    }
    ui.separator();
}

fn matches_filter(commit: &Commit, filter: &str) -> bool {
    if filter.trim().is_empty() {
        return true;
    }
    let subject = commit.subject.to_lowercase();
    let author = commit.author.to_lowercase();
    filter.split_whitespace().all(|part| {
        subject.contains(part)
            || author.contains(part)
            || commit.id.contains(part)
            || commit.date.contains(part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_history_filter_matches_multiple_metadata_fields() {
        let commit = Commit {
            id: "abc123".into(),
            short_id: "abc".into(),
            date: "2026-11-28".into(),
            author: "Élodie Builder".into(),
            subject: "Revise spawn point".into(),
        };
        for filter in ["", "spawn élodie", "123 2026", "point builder abc"] {
            assert!(matches_filter(&commit, filter), "{filter}");
        }
        assert!(!matches_filter(&commit, "spawn unknown"));
    }
}
