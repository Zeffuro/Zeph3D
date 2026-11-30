use std::sync::OnceLock;

use eframe::egui;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use x11_dl::xlib::Xlib;

const SAMPLE: &str = "zeph-x11-file-drop-point";

#[derive(Clone)]
struct Position(Option<egui::Pos2>);

pub(in crate::editor) fn capture_x11_file_drop(ctx: &egui::Context, frame: &eframe::Frame) {
    let active = ctx
        .input(|input| !input.raw.hovered_files.is_empty() || !input.raw.dropped_files.is_empty());
    if active {
        let point = position_in_window(frame, ctx.pixels_per_point());
        ctx.data_mut(|data| {
            let id = egui::Id::new(SAMPLE);
            if let Some(point) = point {
                data.insert_temp(id, point);
            } else {
                data.remove::<Position>(id);
            }
        });
    }
}

pub(super) fn sampled_position(ctx: &egui::Context) -> Option<Option<egui::Pos2>> {
    ctx.data(|data| data.get_temp::<Position>(egui::Id::new(SAMPLE)))
        .map(|position| position.0)
}

fn position_in_window(frame: &eframe::Frame, pixels_per_point: f32) -> Option<Position> {
    let (RawDisplayHandle::Xlib(display), RawWindowHandle::Xlib(window)) = (
        frame.display_handle().ok()?.as_raw(),
        frame.window_handle().ok()?.as_raw(),
    ) else {
        return None;
    };
    let point = sample(display, window)
        .map(|[x, y]| egui::pos2(x as f32 / pixels_per_point, y as f32 / pixels_per_point));
    Some(Position(point))
}

fn sample(
    display: raw_window_handle::XlibDisplayHandle,
    window: raw_window_handle::XlibWindowHandle,
) -> Option<[i32; 2]> {
    static XLIB: OnceLock<Option<Xlib>> = OnceLock::new();
    let xlib = XLIB.get_or_init(|| Xlib::open().ok()).as_ref()?;
    let display = display.display?;
    let (mut root, mut child, mut root_x, mut root_y, mut x, mut y, mut mask) =
        (0, 0, 0, 0, 0, 0, 0);
    // Winit drops the XDND coordinates, and the drag source can own pointer motion.
    // The frame keeps the Xlib connection and window alive while we query them.
    let same_screen = unsafe {
        (xlib.XQueryPointer)(
            display.as_ptr().cast(),
            window.window,
            &mut root,
            &mut child,
            &mut root_x,
            &mut root_y,
            &mut x,
            &mut y,
            &mut mask,
        )
    };
    (same_screen != 0).then_some([x, y])
}
