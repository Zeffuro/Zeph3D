use std::sync::Arc;
use winit::window::{CursorGrabMode, Window};

#[derive(Default)]
pub(super) enum CameraOrbit {
    #[default]
    Idle,
    Implicit,
    Relative(Grab),
    Automatic(Grab),
    Unavailable,
    Absolute,
}

impl CameraOrbit {
    pub(super) fn pointer_free(menu: Option<&zeph_ui::menu::Menu>) -> bool {
        !menu.is_some_and(|menu| menu.captures_gameplay() || menu.ui().captures(0))
    }

    pub(super) fn origin(window: &Window, cached: Option<[f64; 2]>) -> Option<[f64; 2]> {
        if !window.has_focus() {
            return None;
        }
        #[cfg(windows)]
        let cached = windows::client_cursor(window).or(cached);
        cached.filter(|&point| inside(point, window.inner_size()))
    }

    pub(super) fn grabbed(&self) -> bool {
        matches!(self, Self::Automatic(_) | Self::Relative(_))
    }

    pub(super) fn sync_lock(&mut self, window: &Arc<Window>, wanted: bool) {
        if !wanted {
            if matches!(self, Self::Automatic(_) | Self::Unavailable) {
                *self = Self::Idle;
            }
        } else if matches!(self, Self::Idle) && window.has_focus() {
            *self = Grab::start(window, None).map_or(Self::Unavailable, Self::Automatic);
        }
    }

    pub(super) fn start(window: &Arc<Window>, capture: bool, cursor: [f64; 2]) -> Self {
        if !capture {
            return Self::Absolute;
        }
        if let Some(grab) = Grab::start(window, Some(cursor)) {
            Self::Relative(grab)
        } else if cfg!(windows) {
            Self::Implicit
        } else {
            Self::Absolute
        }
    }

    pub(super) fn release_drag(&mut self) -> Option<[f64; 2]> {
        if matches!(self, Self::Automatic(_)) {
            return None;
        }
        let Self::Relative(mut grab) = std::mem::take(self) else {
            return None;
        };
        grab.release_drag()
    }

    pub(super) fn relative(&self, delta: (f64, f64), scale: f64) -> Option<[f32; 2]> {
        match self {
            Self::Implicit => {}
            Self::Relative(grab) if grab.window.has_focus() => {}
            Self::Automatic(lock) if lock.window.has_focus() => return raw_rotation(delta),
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
    origin: Option<[f64; 2]>,
    window: Arc<Window>,
    #[cfg(windows)]
    clip: windows::Clip,
}

impl Grab {
    fn start(window: &Arc<Window>, origin: Option<[f64; 2]>) -> Option<Self> {
        #[cfg(windows)]
        let clip = windows::Clip::start(window)?;
        #[cfg(not(windows))]
        {
            [CursorGrabMode::Locked, CursorGrabMode::Confined]
                .into_iter()
                .find(|&mode| window.set_cursor_grab(mode).is_ok())?;
            window.set_cursor_visible(false);
        }
        Some(Self {
            origin,
            window: Arc::clone(window),
            #[cfg(windows)]
            clip,
        })
    }

    fn release_drag(&mut self) -> Option<[f64; 2]> {
        let [x, y] = self.origin?;
        let size = self.window.inner_size();
        if !self.window.has_focus() || !inside([x, y], size) {
            return None;
        }
        #[cfg(windows)]
        if !self.clip.owned() {
            return None;
        }
        self.window.set_cursor_grab(CursorGrabMode::None).ok()?;
        if !self.window.has_focus() {
            return None;
        }
        self.window
            .set_cursor_position(winit::dpi::PhysicalPosition::new(x, y))
            .ok()?;
        Some([x, y])
    }
}

pub(super) fn inside([x, y]: [f64; 2], size: winit::dpi::PhysicalSize<u32>) -> bool {
    (0.0..f64::from(size.width)).contains(&x) && (0.0..f64::from(size.height)).contains(&y)
}

impl Drop for Grab {
    fn drop(&mut self) {
        let _ = self.window.set_cursor_grab(CursorGrabMode::None);
        self.window.set_cursor_visible(true);
    }
}

#[cfg(windows)]
mod windows {
    use super::{CursorGrabMode, Window};
    use windows_sys::Win32::{
        Foundation::RECT,
        UI::WindowsAndMessaging::{
            ClipCursor, GetClipCursor, GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN,
            SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        },
    };

    pub(super) struct Clip([i32; 4]);

    pub(super) fn client_cursor(window: &Window) -> Option<[f64; 2]> {
        // A stationary pointer may not generate a move after focus returns.
        let origin = window.inner_position().ok()?;
        let mut point = windows_sys::Win32::Foundation::POINT::default();
        (unsafe { GetCursorPos(&mut point) } != 0)
            .then(|| [f64::from(point.x - origin.x), f64::from(point.y - origin.y)])
    }

    impl Clip {
        pub(super) fn owned(&self) -> bool {
            active_clip() == Some(self.0)
        }

        pub(super) fn start(window: &Window) -> Option<Self> {
            let previous = active_clip()?;
            if !window.has_focus() || previous != desktop_rect() {
                return None;
            }
            window.set_cursor_grab(CursorGrabMode::Confined).ok()?;
            // Winit centers a confined cursor when it becomes hidden.
            window.set_cursor_visible(false);
            if let Some(bounds) = active_clip().filter(|&[x, y, r, b]| r - x == 1 && b - y == 1) {
                return Some(Self(bounds));
            }
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            window.set_cursor_visible(true);
            None
        }
    }

    impl Drop for Clip {
        fn drop(&mut self) {
            // Winit only clears the OS clip while focused.
            if self.owned() {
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
    scaled_rotation((x, y), -0.012 / scale)
}

fn raw_rotation(delta: (f64, f64)) -> Option<[f32; 2]> {
    // Relative device counts are independent of the window's display scale.
    scaled_rotation(delta, -0.0025)
}

fn scaled_rotation((x, y): (f64, f64), sensitivity: f64) -> Option<[f32; 2]> {
    let rotation = [(x * sensitivity) as f32, (y * sensitivity) as f32];
    (rotation != [0.0; 2] && rotation.iter().all(|axis| axis.is_finite())).then_some(rotation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_grab_waits_for_a_held_hud_pointer_to_release() -> anyhow::Result<()> {
        use zeph_ui::menu::{Command, Menu, PointerPhase};

        let bytes = include_bytes!("../../../../projects/showcase/assets/ui/workshop.json");
        let mut menu = Menu::new(zeph_ui::Document::from_json(bytes)?)?;
        menu.layout([960.0, 600.0], [0.0; 4])?;
        assert!(CameraOrbit::pointer_free(Some(&menu)));
        menu.command(Command::Pointer {
            id: 0,
            phase: PointerPhase::Down,
            position: [900.0, 30.0],
        })?;
        assert!(!menu.captures_gameplay());
        assert!(!CameraOrbit::pointer_free(Some(&menu)));
        menu.command(Command::Pointer {
            id: 0,
            phase: PointerPhase::Up,
            position: [300.0, 300.0],
        })?;
        assert!(CameraOrbit::pointer_free(Some(&menu)));
        Ok(())
    }

    #[test]
    fn drag_origin_must_still_be_inside_the_client() {
        let size = winit::dpi::PhysicalSize::new(800, 600);
        assert!(inside([799.0, 0.0], size));
        for point in [[800.0, 0.0], [-1.0, 20.0], [1.0, 600.0], [f64::NAN, 1.0]] {
            assert!(!inside(point, size));
        }
        let mut orbit = CameraOrbit::Absolute;
        assert!(orbit.release_drag().is_none());
        assert!(matches!(orbit, CameraOrbit::Idle));
    }

    #[test]
    fn locked_counts_preserve_small_opposite_turns_and_drag_keeps_its_scale() {
        assert_eq!(raw_rotation((1., -1.)), Some([-0.0025, 0.0025]));
        assert_eq!(raw_rotation((-1., 1.)), Some([0.0025, -0.0025]));
        assert_eq!(raw_rotation((0., 0.)), None);
        assert_eq!(raw_rotation((f64::NAN, 1.)), None);
        assert_eq!(rotation((1., -1.), 2.), Some([-0.006, 0.006]));
    }
}
