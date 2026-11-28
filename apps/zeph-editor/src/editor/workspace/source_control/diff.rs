use eframe::egui::{self, Color32};

use super::{ChangedFile, DiffContext, Patch, files::path_label, git::AssetVersion};

pub(super) fn show(
    ui: &mut egui::Ui,
    context: &DiffContext,
    file: &ChangedFile,
    patches: &[Patch],
    busy: bool,
) {
    let path = path_label(file);
    ui.add(egui::Label::new(egui::RichText::new(&path).strong()).truncate())
        .on_hover_text(&path);
    if let DiffContext::History(commit) = context {
        ui.monospace(&commit[..12]);
    }
    ui.separator();
    if busy {
        ui.spinner();
        return;
    }
    egui::ScrollArea::both()
        .id_salt(("git-patch", context, &file.path))
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            for patch in patches {
                ui.strong(patch.kind.label());
                if patch.truncated {
                    ui.weak("Preview limited to 64 KiB.");
                }
                if patch.text.is_empty() {
                    ui.weak("No patch available. Refresh to check for newer changes.");
                } else if let Some(asset) = &patch.asset {
                    asset_change(ui, &asset.before, &asset.after);
                    ui.collapsing("Raw Git patch", |ui| patch_text(ui, &patch.text));
                } else {
                    patch_text(ui, &patch.text);
                }
            }
        });
}

fn patch_text(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(colored_patch(ui, text))
            .extend()
            .selectable(true),
    );
}

fn asset_change(ui: &mut egui::Ui, before: &AssetVersion, after: &AssetVersion) {
    ui.horizontal_top(|ui| {
        for (heading, version) in [("Before", before), ("After", after)] {
            ui.group(|ui| {
                ui.vertical(|ui| {
                    ui.strong(heading);
                    match version {
                        AssetVersion::Absent => {
                            ui.weak("File absent");
                        }
                        AssetVersion::Unavailable(error) => {
                            ui.label("Asset details unavailable").on_hover_text(error);
                        }
                        AssetVersion::Summary(rows) => {
                            egui::Grid::new(heading)
                                .spacing([14.0, 4.0])
                                .show(ui, |ui| {
                                    for (label, value) in rows {
                                        ui.weak(*label);
                                        ui.label(value);
                                        ui.end_row();
                                    }
                                });
                        }
                    }
                });
            });
        }
    });
}

fn hunk_start(header: &str) -> Option<[usize; 2]> {
    let mut parts = header.split_whitespace();
    (parts.next()? == "@@").then_some(())?;
    let start = |part: &str, sign| part.strip_prefix(sign)?.split(',').next()?.parse().ok();
    Some([start(parts.next()?, '-')?, start(parts.next()?, '+')?])
}

fn colored_patch(ui: &egui::Ui, text: &str) -> egui::text::LayoutJob {
    let visual = ui.visuals();
    let [added, removed, hunk] = if visual.dark_mode {
        [[143, 228, 172], [255, 163, 170], [161, 206, 255]]
    } else {
        [[15, 92, 48], [145, 22, 38], [24, 70, 135]]
    }
    .map(|rgb| egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
    let font_id = egui::TextStyle::Monospace.resolve(ui.style());
    let mut hunk_lines = None;
    let line_number_width = 5;
    let mut job = egui::text::LayoutJob::default();
    for line in text.split_inclusive('\n') {
        if line.starts_with("diff ") {
            hunk_lines = None;
        }
        let gutter = egui::TextFormat {
            font_id: font_id.clone(),
            color: visual.weak_text_color(),
            ..Default::default()
        };
        let mut background = Color32::TRANSPARENT;
        let color = match (line.as_bytes().first().copied(), hunk_lines.as_mut()) {
            (Some(b'@'), _) if line.starts_with("@@") => {
                hunk_lines = hunk_start(line);
                hunk
            }
            (Some(marker @ (b'+' | b'-' | b' ')), Some(lines)) => {
                let old = (marker != b'+')
                    .then(|| {
                        let current = lines[0];
                        lines[0] = current.saturating_add(1);
                        current.to_string()
                    })
                    .unwrap_or_default();
                let new = (marker != b'-')
                    .then(|| {
                        let current = lines[1];
                        lines[1] = current.saturating_add(1);
                        current.to_string()
                    })
                    .unwrap_or_default();
                job.append(
                    &format!("{old:>line_number_width$} {new:>line_number_width$}  "),
                    0.0,
                    gutter,
                );
                match marker {
                    b'+' => {
                        background = Color32::from_rgba_unmultiplied(57, 138, 82, 42);
                        added
                    }
                    b'-' => {
                        background = Color32::from_rgba_unmultiplied(171, 56, 70, 42);
                        removed
                    }
                    _ => visual.text_color(),
                }
            }
            _ => visual.weak_text_color(),
        };
        job.append(
            line,
            0.0,
            egui::TextFormat {
                font_id: font_id.clone(),
                color,
                background,
                ..Default::default()
            },
        );
    }
    job
}
