use std::collections::VecDeque;

use eframe::egui;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use smithay_clipboard::{FileDragContext, FileDragSubscription, PositionedFiles};

const POSITIONS: &str = "zeph-wayland-file-drop-positions";
const CONTEXT: &str = "zeph-wayland-file-drop-context";

#[derive(Clone)]
struct Positions {
    generation: u64,
    hovered: Option<egui::Pos2>,
    dropped: Option<egui::Pos2>,
}

pub(in crate::editor) struct WaylandFileDrops {
    subscription: FileDragSubscription,
    context: FileDragContext,
    releases: VecDeque<PositionedFiles>,
}

impl WaylandFileDrops {
    pub(in crate::editor) fn new(context: &eframe::CreationContext<'_>) -> Option<Self> {
        let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(window)) = (
            context.display_handle().ok()?.as_raw(),
            context.window_handle().ok()?.as_raw(),
        ) else {
            return None;
        };
        let egui_ctx = context.egui_ctx.clone();
        let drop_context = FileDragContext::default();
        egui_ctx.data_mut(|data| data.insert_temp(egui::Id::new(CONTEXT), drop_context.clone()));
        let subscription = FileDragSubscription::new(
            display.display,
            window.surface,
            drop_context.clone(),
            move || {
                egui_ctx.request_repaint_of(egui::ViewportId::ROOT);
            },
        );
        Some(Self {
            subscription,
            context: drop_context,
            releases: VecDeque::new(),
        })
    }

    pub(in crate::editor) fn capture(&mut self, ctx: &egui::Context) {
        let updates = self.subscription.updates();
        let generation = self.context.generation();
        let current = |files: &PositionedFiles| files.context_generation == generation;
        let hovered = updates.hovered.filter(current);
        self.releases.extend(updates.dropped);
        self.releases.retain(current);
        let released = if ctx.current_pass_index() == 0 {
            self.releases.pop_front()
        } else {
            None
        };
        if !self.releases.is_empty() {
            ctx.request_repaint();
        }

        // Wayland surface units already exclude the compositor scale.
        let zoom = ctx.zoom_factor() as f64;
        let position = |files: &PositionedFiles| {
            let [x, y] = files.logical_position;
            egui::pos2((x / zoom) as f32, (y / zoom) as f32)
        };
        let positions = Positions {
            generation,
            hovered: hovered.as_ref().map(position),
            dropped: released.as_ref().map(position),
        };
        ctx.data_mut(|data| data.insert_temp(egui::Id::new(POSITIONS), positions));

        ctx.input_mut(|input| {
            input.raw.hovered_files = hovered
                .iter()
                .flat_map(|files| {
                    files.paths.iter().map(|path| egui::HoveredFile {
                        path: Some(path.clone()),
                        ..Default::default()
                    })
                })
                .collect();
            if let Some(files) = released {
                input.raw.dropped_files = files
                    .paths
                    .iter()
                    .map(|path| egui::DroppedFile {
                        path: Some(path.clone()),
                        ..Default::default()
                    })
                    .collect();
            }
        });
    }
}

pub(in crate::editor) fn invalidate_wayland_file_drops(ctx: &egui::Context) {
    let (context, sampled) = ctx.data(|data| {
        (
            data.get_temp::<FileDragContext>(egui::Id::new(CONTEXT)),
            data.get_temp::<Positions>(egui::Id::new(POSITIONS)),
        )
    });
    let Some(context) = context else { return };
    context.invalidate();
    if let Some(sampled) = sampled {
        // The current UI pass may have injected files before changing scenes.
        ctx.input_mut_for(egui::ViewportId::ROOT, |input| {
            if sampled.hovered.is_some() {
                input.raw.hovered_files.clear();
            }
            if sampled.dropped.is_some() {
                input.raw.dropped_files.clear();
            }
        });
    }
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

pub(super) fn current_generation(ctx: &egui::Context) -> Option<u64> {
    ctx.data(|data| data.get_temp::<FileDragContext>(egui::Id::new(CONTEXT)))
        .map(|context| context.generation())
}

pub(super) fn sampled_position(
    ctx: &egui::Context,
    released: bool,
) -> Option<Option<(egui::Pos2, u64)>> {
    if ctx.viewport_id() != egui::ViewportId::ROOT {
        return None;
    }
    ctx.data(|data| data.get_temp::<Positions>(egui::Id::new(POSITIONS)))
        .map(|positions| {
            let point = if released {
                positions.dropped
            } else {
                positions.hovered
            };
            point.map(|point| (point, positions.generation))
        })
}
