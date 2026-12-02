use eframe::egui;

use super::{
    animation::{DraggedAnimationGraph, DraggedBehaviorGraph},
    assets::DraggedAsset,
    prefabs::DraggedPrefab,
};

const STATE: egui::Id = egui::Id::NULL;

#[derive(Clone)]
pub(super) enum Payload {
    Asset(DraggedAsset),
    Prefab(DraggedPrefab),
    AnimationGraph(DraggedAnimationGraph),
    BehaviorGraph(DraggedBehaviorGraph),
}

#[derive(Clone)]
struct Row {
    rect: egui::Rect,
    layer: egui::LayerId,
    payload: Payload,
}

#[derive(Clone, Default)]
struct DockDrag {
    frame: u64,
    rows: Vec<Row>,
    press: Option<(egui::Pos2, Payload)>,
}

pub(super) fn register(response: &egui::Response, payload: impl FnOnce() -> Payload) {
    if response.ctx.viewport_id() != egui::ViewportId::ROOT
        || !response.enabled()
        || !response.interact_rect.is_positive()
    {
        return;
    }
    let row = Row {
        rect: response.interact_rect,
        layer: response.layer_id,
        payload: payload(),
    };
    response.ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<DockDrag>(STATE)
            .rows
            .push(row);
    });
}

pub(super) fn begin(ctx: &egui::Context, enabled: bool) {
    if ctx.current_pass_index() != 0 {
        ctx.data_mut(|data| {
            data.get_temp_mut_or_default::<DockDrag>(STATE).rows.clear();
        });
        return;
    }
    let mut state = ctx
        .data_mut(|data| data.remove_temp::<DockDrag>(STATE))
        .unwrap_or_default();
    let frame = ctx.cumulative_frame_nr();
    if !enabled || state.frame.checked_add(1) != Some(frame) {
        state.press = None;
        state.rows.clear();
    }
    if enabled {
        restore_quick_drag(ctx, &mut state);
    }
    state.frame = frame;
    state.rows.clear();
    ctx.data_mut(|data| data.insert_temp(STATE, state));
}

fn restore_quick_drag(ctx: &egui::Context, state: &mut DockDrag) {
    let (active, position, primary_down, buttons) = ctx.input(|input| {
        let active = input.focused
            && !input.raw.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::PointerGone
                        | egui::Event::Key {
                            key: egui::Key::Escape,
                            pressed: true,
                            ..
                        }
                )
            });
        let buttons = input
            .raw
            .events
            .iter()
            .filter_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => Some((*pos, *button, *pressed)),
                _ => None,
            })
            .collect::<Vec<_>>();
        (
            active,
            input.pointer.interact_pos(),
            input.pointer.primary_down(),
            buttons,
        )
    });
    if !active || egui::DragAndDrop::has_any_payload(ctx) {
        state.press = None;
        return;
    }

    // egui resolves widgets using the frame's final pointer position. Keep the
    // source at mouse-down when the move and release arrive in the same frame.
    let mut release = None;
    for (pos, button, pressed) in buttons {
        release = None;
        if button != egui::PointerButton::Primary {
            state.press = None;
        } else if pressed {
            let layer = ctx.layer_id_at(pos);
            state.press = state
                .rows
                .iter()
                .rev()
                .find(|row| row.rect.contains(pos) && Some(row.layer) == layer)
                .map(|row| (pos, row.payload.clone()));
        } else if let Some((origin, payload)) = state.press.take() {
            let threshold = ctx.options(|options| options.input_options.max_click_dist);
            if position == Some(pos) && origin.distance(pos) > threshold {
                release = Some(payload);
            }
        }
    }
    if !primary_down {
        state.press = None;
    }
    match release {
        Some(Payload::Asset(asset)) => egui::DragAndDrop::set_payload(ctx, asset),
        Some(Payload::Prefab(prefab)) => egui::DragAndDrop::set_payload(ctx, prefab),
        Some(Payload::AnimationGraph(graph)) => egui::DragAndDrop::set_payload(ctx, graph),
        Some(Payload::BehaviorGraph(graph)) => egui::DragAndDrop::set_payload(ctx, graph),
        None => {}
    }
}
