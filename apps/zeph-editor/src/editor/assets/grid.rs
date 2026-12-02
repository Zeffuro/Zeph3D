use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::mpsc::TryRecvError,
    time::Duration,
};

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, pos2, vec2};
use zeph_asset::{AssetId, ContentHash};

use super::{
    AssetBrowser, BrowserKind, THUMBNAILS,
    jobs::{Job, JobKind, JobResult},
    row_actions::SceneCreation,
    thumbnail::{self, ThumbnailSize},
    thumbnail_texture,
    view::{asset_name, asset_type_label},
};
use crate::editor::theme;

const CARD_WIDTH: f32 = 108.0;
const CARD_HEIGHT: f32 = 88.0;

#[derive(Default)]
pub(super) struct Thumbnails {
    pending: Option<Pending>,
    failed: VecDeque<(PathBuf, ContentHash, ThumbnailSize)>,
}

struct Pending {
    job: Job,
    path: PathBuf,
    hash: ContentHash,
    size: ThumbnailSize,
}

impl Thumbnails {
    pub fn clear_failures(&mut self) {
        self.failed.clear();
    }

    pub(super) fn failed(&self, path: &Path, hash: ContentHash) -> bool {
        self.failed_at(path, hash, ThumbnailSize::Standard)
    }

    fn failed_at(&self, path: &Path, hash: ContentHash, size: ThumbnailSize) -> bool {
        self.failed
            .iter()
            .any(|(file, expected, preview)| file == path && *expected == hash && *preview == size)
    }

    pub(super) fn pending_for(&self, path: &Path, hash: ContentHash) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.path == path && pending.hash == hash)
    }
}

impl AssetBrowser {
    pub(super) fn show_grid(
        &mut self,
        ui: &mut egui::Ui,
        show_thumbnails: bool,
        create: &mut SceneCreation,
    ) -> Option<(usize, bool)> {
        let count = self.displayed().len();
        let gap = ui.spacing().item_spacing.x;
        let columns = ((ui.available_width() + gap) / (CARD_WIDTH + gap)).max(1.0) as usize;
        let mut selected = None;
        let mut load = None;
        let preview_has_priority =
            self.details_open && self.mesh_preview.tab_open && self.mesh_preview.needs_thumbnail;
        let mut thumbnail_slots = if show_thumbnails { THUMBNAILS - 2 } else { 0 };
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("asset-grid")
            .auto_shrink([false, true]);
        if let Some(position) = self.take_selection_scroll() {
            let row = position / columns;
            scroll = scroll
                .vertical_scroll_offset(row as f32 * (CARD_HEIGHT + ui.spacing().item_spacing.y));
        }
        scroll.show_rows(ui, CARD_HEIGHT, count.div_ceil(columns), |ui, rows| {
            let width = ((ui.available_width() + gap) / columns as f32 - gap).max(0.0);
            for row in rows {
                let start = row * columns;
                let cards = start..(start + columns).min(count);
                #[cfg(test)]
                {
                    self.drawn_rows += cards.len();
                }
                ui.horizontal(|ui| {
                    for item in cards {
                        let number = self.displayed()[item];
                        let preview =
                            thumbnail_slots > 0 && self.row_thumbnail_key(number).is_some();
                        if preview {
                            thumbnail_slots -= 1;
                            if !preview_has_priority
                                && load.is_none()
                                && self.grid_thumbnail_missing(number)
                            {
                                load = Some(number);
                            }
                        }
                        let response = self.show_card(ui, number, width, preview, create);
                        if response.clicked() || response.double_clicked() {
                            selected = Some((number, response.double_clicked()));
                        }
                    }
                });
            }
        });
        if let Some(number) = load {
            self.start_grid_thumbnail(number);
        }
        self.repaint_thumbnails(ui.ctx(), load.is_some());
        selected
    }

    pub(super) fn repaint_thumbnails(&self, ctx: &egui::Context, retry: bool) {
        if retry || self.grid_thumbnails.borrow().pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    pub(super) fn grid_thumbnail_missing(&self, number: usize) -> bool {
        let Some((path, hash)) = self.row_thumbnail_key(number) else {
            return false;
        };
        !self.grid_thumbnails.borrow().failed(path, hash)
            && !self
                .thumbnails
                .borrow()
                .iter()
                .any(|entry| entry.thumbnail.path == path && entry.thumbnail.hash == hash)
    }

    pub(super) fn start_grid_thumbnail(&self, number: usize) {
        self.start_thumbnail(number, ThumbnailSize::Standard);
    }

    pub fn texture_atlas(
        &self,
        ui: &egui::Ui,
        id: &AssetId,
    ) -> Result<Option<egui::TextureId>, &'static str> {
        let row = self
            .index
            .cooked_row(id)
            .ok_or("The cooked atlas preview is unavailable.")?;
        let (path, hash) = self
            .row_thumbnail_key(row)
            .ok_or("The cooked atlas preview is unavailable.")?;
        if let Some(entry) = self
            .atlas_thumbnail
            .borrow_mut()
            .as_mut()
            .filter(|entry| entry.thumbnail.path == path && entry.thumbnail.hash == hash)
        {
            return Ok(Some(entry.display(ui).0));
        }
        let size = ThumbnailSize::Atlas;
        if self.grid_thumbnails.borrow().failed_at(path, hash, size) {
            return Err("The cooked atlas preview could not be loaded.");
        }
        self.start_thumbnail(row, size);
        self.repaint_thumbnails(ui.ctx(), true);
        Ok(None)
    }

    fn start_thumbnail(&self, row: usize, size: ThumbnailSize) {
        let mut thumbnails = self.grid_thumbnails.borrow_mut();
        if thumbnails.pending.is_some() {
            return;
        }
        if self
            .job
            .as_ref()
            .is_some_and(|job| job.kind == JobKind::Thumbnail)
        {
            return;
        }
        let Some(request) = self.thumbnail_request(row, size) else {
            return;
        };
        let path = request.path.clone();
        let hash = request.preview_hash;
        let root = self.root.clone();
        if let Ok(job) = Job::start(JobKind::Thumbnail, move |progress| {
            Ok(JobResult::Thumbnail(thumbnail::load(
                &root, request, progress,
            )?))
        }) {
            thumbnails.pending = Some(Pending {
                job,
                path,
                hash,
                size,
            });
        }
    }

    pub(super) fn poll_grid_thumbnail(&mut self) -> bool {
        let thumbnails = self.grid_thumbnails.get_mut();
        let Some(pending) = &thumbnails.pending else {
            return false;
        };
        let result = match pending.job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Thumbnail worker stopped")),
        };
        let pending = thumbnails.pending.take().expect("running thumbnail");
        match result {
            Ok(JobResult::Thumbnail(thumbnail)) => self.cache_thumbnail(thumbnail),
            Ok(_) => unreachable!("grid owns thumbnail jobs"),
            Err(_) => {
                if thumbnails.failed.len() == THUMBNAILS {
                    thumbnails.failed.pop_front();
                }
                thumbnails
                    .failed
                    .push_back((pending.path, pending.hash, pending.size));
            }
        }
        true
    }

    fn show_card(
        &mut self,
        ui: &mut egui::Ui,
        number: usize,
        width: f32,
        preview: bool,
        create: &mut SceneCreation,
    ) -> egui::Response {
        let file = &self.index.files[number];
        let (_, rect) = ui.allocate_space(vec2(width, CARD_HEIGHT));
        let response = ui.interact(
            rect,
            ui.make_persistent_id(("asset-card", &self.root, &file.path)),
            self.asset_sense(number),
        );
        let selected = self.selected.as_deref() == Some(file.path.as_path());
        let name = asset_name(file);
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                selected,
                name.as_ref(),
            )
        });
        if ui.is_rect_visible(rect) && rect.width() >= 10.0 {
            let visuals = ui.style().interact_selectable(&response, selected);
            let painter = ui.painter_at(rect);
            painter.rect(
                rect,
                4,
                if selected || response.hovered() {
                    visuals.weak_bg_fill
                } else {
                    ui.visuals().widgets.inactive.weak_bg_fill
                },
                visuals.bg_stroke,
                egui::StrokeKind::Inside,
            );
            let center = pos2(rect.center().x, rect.top() + 29.0);
            let preview = preview
                .then(|| self.row_thumbnail_key(number))
                .flatten()
                .and_then(|(path, hash)| {
                    thumbnail_texture(ui, &mut self.thumbnails.borrow_mut(), path, hash)
                });
            if let Some((texture, size)) = preview {
                let available = rect.width() - 10.0;
                let scale = (available / size.x).min(44.0 / size.y);
                painter.image(
                    texture,
                    Rect::from_center_size(center, size * scale),
                    Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                type_icon(
                    &painter,
                    center,
                    file.kind,
                    Stroke::new(
                        1.4,
                        if selected {
                            theme::accent(ui)
                        } else {
                            ui.visuals().weak_text_color()
                        },
                    ),
                );
            }
            let problems = self.index.problems[number];
            card_label(
                ui,
                &painter,
                rect,
                58.0,
                &name,
                egui::TextStyle::Button,
                ui.visuals().text_color(),
            );
            let detail = asset_type_label(file.kind, file.source, problems);
            let color = if problems == 0 {
                ui.visuals().weak_text_color()
            } else {
                ui.visuals().warn_fg_color
            };
            card_label(
                ui,
                &painter,
                rect,
                72.0,
                &detail,
                egui::TextStyle::Small,
                color,
            );
        }
        self.asset_response(response, number, create)
    }
}

fn card_label(
    ui: &egui::Ui,
    painter: &egui::Painter,
    rect: Rect,
    offset: f32,
    label: &str,
    style: egui::TextStyle,
    color: Color32,
) {
    let galley = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (rect.width() - 10.0).max(0.0),
        style,
    );
    painter.galley(
        pos2(rect.center().x - galley.size().x * 0.5, rect.top() + offset),
        galley,
        color,
    );
}

pub(super) fn type_icon(painter: &egui::Painter, center: Pos2, kind: BrowserKind, stroke: Stroke) {
    let at = |x, y| center + vec2(x, y);
    let line = |points: &[(f32, f32)]| {
        painter.add(egui::Shape::line(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            stroke,
        ));
    };
    let frame = Rect::from_center_size(center, vec2(27.0, 20.0));
    let outline = || painter.rect_stroke(frame, 2, stroke, egui::StrokeKind::Inside);
    match kind {
        BrowserKind::Mesh => {
            line(&[
                (0., -13.),
                (11., -7.),
                (11., 6.),
                (0., 12.),
                (-11., 6.),
                (-11., -7.),
                (0., -13.),
            ]);
            line(&[(-11., -7.), (0., -1.), (11., -7.)]);
            line(&[(0., -1.), (0., 12.)]);
        }
        BrowserKind::Texture => {
            outline();
            line(&[(-12., 6.), (-5., -1.), (1., 5.), (6., 0.), (12., 6.)]);
            painter.circle_stroke(at(6., -4.), 2.2, stroke);
        }
        BrowserKind::Audio => line(&[
            (-13., 0.),
            (-10., 0.),
            (-7., -6.),
            (-4., 7.),
            (-1., -10.),
            (2., 10.),
            (5., -6.),
            (8., 4.),
            (11., 0.),
            (13., 0.),
        ]),
        BrowserKind::Animation => {
            outline();
            line(&[(-3., -5.), (5., 0.), (-3., 5.), (-3., -5.)]);
        }
        BrowserKind::Environment => {
            painter.circle_stroke(center, 5.0, stroke);
            for direction in [
                vec2(1., 0.),
                vec2(0., 1.),
                vec2(0.707, 0.707),
                vec2(-0.707, 0.707),
            ] {
                painter.line_segment(
                    [center + direction * 8.0, center + direction * 12.0],
                    stroke,
                );
                painter.line_segment(
                    [center - direction * 8.0, center - direction * 12.0],
                    stroke,
                );
            }
        }
        BrowserKind::RuntimeUi => {
            outline();
            line(&[(-12., -4.), (12., -4.)]);
            line(&[(-4., -4.), (-4., 9.)]);
        }
        BrowserKind::Font => {
            line(&[(-9., 7.), (0., -9.), (9., 7.)]);
            line(&[(-5., 1.), (5., 1.)]);
        }
        BrowserKind::Script | BrowserKind::Plugin | BrowserKind::Shader => {
            line(&[(-7., -5.), (-13., 0.), (-7., 5.)]);
            line(&[(7., -5.), (13., 0.), (7., 5.)]);
            line(&[(3., -8.), (-3., 8.)]);
        }
        BrowserKind::Source | BrowserKind::Cooked => {
            line(&[
                (-8., -12.),
                (3., -12.),
                (8., -7.),
                (8., 12.),
                (-8., 12.),
                (-8., -12.),
            ]);
            line(&[(3., -12.), (3., -7.), (8., -7.)]);
            line(&[(-4., 0.), (4., 0.)]);
            line(&[(-4., 4.), (4., 4.)]);
        }
    }
}
