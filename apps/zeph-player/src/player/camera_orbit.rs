use std::sync::Arc;
use winit::window::{CursorGrabMode, Window};

#[derive(Default)]
pub(super) enum CameraOrbit {
    #[default]
    Idle,
    Implicit,
    Relative(Grab),
    Absolute,
}

impl CameraOrbit {
    pub(super) fn start(window: &Arc<Window>, capture: bool) -> Self {
        if !capture {
            return Self::Absolute;
        }
        if let Some(grab) = Grab::start(window) {
            Self::Relative(grab)
        } else if cfg!(windows) {
            Self::Implicit
        } else {
            Self::Absolute
        }
    }

    pub(super) fn relative(&self, delta: (f64, f64), scale: f64) -> Option<[f32; 2]> {
        match self {
            Self::Implicit => {}
            Self::Relative(grab) if grab.window.has_focus() => {}
            _ => return None,
        }
        rotation(delta, scale)
    }

    pub(super) fn absolute(
        &self,
        previous: [f64; 2],
        position: [f64; 2],
        scale: f64,
    ) -> Option<[f32; 2]> {
        matches!(self, Self::Absolute)
            .then_some((position[0] - previous[0], position[1] - previous[1]))
            .and_then(|delta| rotation(delta, scale))
    }
}

pub(super) struct Grab {
    window: Arc<Window>,
    #[cfg(windows)]
    _clip: windows::Clip,
}

impl Grab {
    fn start(window: &Arc<Window>) -> Option<Self> {
        #[cfg(windows)]
        let clip = windows::Clip::start(window)?;
        #[cfg(not(windows))]
        [CursorGrabMode::Locked, CursorGrabMode::Confined]
            .into_iter()
            .find(|&mode| window.set_cursor_grab(mode).is_ok())?;
        Some(Self {
            window: Arc::clone(window),
            #[cfg(windows)]
            _clip: clip,
        })
    }
}

impl Drop for Grab {
    fn drop(&mut self) {
        let _ = self.window.set_cursor_grab(CursorGrabMode::None);
    }
}

#[cfg(windows)]
mod windows {
    use super::{CursorGrabMode, Window};
    use windows_sys::Win32::{
        Foundation::RECT,
        UI::WindowsAndMessaging::{
            ClipCursor, GetClipCursor, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
            SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        },
    };

    pub(super) struct Clip([i32; 4]);

    impl Clip {
        pub(super) fn start(window: &Window) -> Option<Self> {
            let previous = active_clip()?;
            if !window.has_focus() || previous != desktop_rect() {
                return None;
            }
            window.set_cursor_grab(CursorGrabMode::Confined).ok()?;
            if let Some(bounds) = active_clip().filter(|&bounds| bounds != previous) {
                return Some(Self(bounds));
            }
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            None
        }
    }

    impl Drop for Clip {
        fn drop(&mut self) {
            // Winit only clears the OS clip while focused.
            if active_clip() == Some(self.0) {
                unsafe { ClipCursor(std::ptr::null()) };
            }
        }
    }

    fn active_clip() -> Option<[i32; 4]> {
        let mut rect = RECT::default();
        (unsafe { GetClipCursor(&mut rect) } != 0).then_some([
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
        ])
    }

    fn desktop_rect() -> [i32; 4] {
        unsafe {
            let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
            [
                x,
                y,
                x + GetSystemMetrics(SM_CXVIRTUALSCREEN),
                y + GetSystemMetrics(SM_CYVIRTUALSCREEN),
            ]
        }
    }
}

fn rotation((x, y): (f64, f64), scale: f64) -> Option<[f32; 2]> {
    let sensitivity = -0.012 / scale;
    let rotation = [(x * sensitivity) as f32, (y * sensitivity) as f32];
    (rotation != [0.0; 2] && rotation.iter().all(|axis| axis.is_finite())).then_some(rotation)
}
