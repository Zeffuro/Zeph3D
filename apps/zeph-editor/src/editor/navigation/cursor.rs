use eframe::egui::{self, Pos2, Rect, ViewportCommand, ViewportId, viewport};

#[cfg(windows)]
pub(in crate::editor) use windows::VisibleClip;

pub(super) struct CursorGrab {
    ctx: egui::Context,
    viewport: ViewportId,
    #[cfg(windows)]
    clip: Option<windows::Clip>,
}

impl CursorGrab {
    pub(super) fn start(ctx: &egui::Context, rect: Rect, last: &mut Pos2) -> Self {
        let viewport = ctx.viewport_id();
        let mode = if cfg!(any(windows, target_os = "macos")) {
            let interior = rect.shrink(1.0);
            *last = if interior.is_positive() {
                interior.clamp(*last)
            } else {
                rect.center()
            };
            let scale = ctx.pixels_per_point();
            *last = ((last.to_vec2() * scale).round() / scale).to_pos2();
            ctx.send_viewport_cmd_to(viewport, ViewportCommand::CursorPosition(*last));
            viewport::CursorGrab::Locked
        } else {
            viewport::CursorGrab::Confined
        };
        #[cfg(windows)]
        let clip = windows::Clip::pending(ctx, *last);
        ctx.send_viewport_cmd_to(viewport, ViewportCommand::CursorGrab(mode));
        Self {
            ctx: ctx.clone(),
            viewport,
            #[cfg(windows)]
            clip,
        }
    }

    #[cfg(windows)]
    pub(super) fn observe(&mut self) {
        if let Some(clip) = &mut self.clip {
            clip.observe();
        }
    }
}

impl Drop for CursorGrab {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(clip) = &self.clip {
            clip.release_if_unfocused();
        }
        self.ctx.send_viewport_cmd_to(
            self.viewport,
            ViewportCommand::CursorGrab(viewport::CursorGrab::None),
        );
    }
}

#[cfg(windows)]
mod windows {
    use eframe::egui::{self, Pos2, Rect};
    use windows_sys::Win32::{
        Foundation::{HWND, RECT},
        UI::WindowsAndMessaging::{
            ClipCursor, GetClipCursor, GetForegroundWindow, GetSystemMetrics, GetWindowInfo,
            GetWindowThreadProcessId, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN, WINDOWINFO,
        },
    };

    pub(in crate::editor) struct VisibleClip {
        window: isize,
        bounds: ClipRect,
        applied: bool,
    }

    impl VisibleClip {
        pub(in crate::editor) fn start(window: isize, rect: Rect, scale: f32) -> Option<Self> {
            if unsafe { GetForegroundWindow() } as isize != window {
                return None;
            }
            let desktop = desktop_rect();
            let bounds = client_rect(window as HWND)?.inside(rect, scale)?;
            if bounds == desktop || active_clip()? != desktop {
                return None;
            }
            Some(Self {
                window,
                bounds,
                applied: false,
            })
        }

        pub(in crate::editor) fn refresh(&mut self, ctx: &egui::Context) {
            let active = active_clip();
            if unsafe { GetForegroundWindow() } as isize != self.window
                || active == Some(self.bounds)
                || active != Some(desktop_rect())
            {
                return;
            }
            if unsafe { ClipCursor(&self.bounds.native()) } != 0 {
                self.applied = true;
                // Winit can clear the clip while applying the viewport's cursor icon.
                ctx.request_repaint();
            }
        }
    }

    impl Drop for VisibleClip {
        fn drop(&mut self) {
            if self.applied && active_clip() == Some(self.bounds) {
                unsafe { ClipCursor(std::ptr::null()) };
            }
        }
    }

    pub(super) struct Clip {
        window: isize,
        client: ClipRect,
        previous: ClipRect,
        expected: ClipRect,
        observed: Option<ClipRect>,
    }

    impl Clip {
        pub(super) fn pending(ctx: &egui::Context, anchor: Pos2) -> Option<Self> {
            ctx.input(|input| input.viewport().inner_rect)?;
            let window = unsafe { GetForegroundWindow() };
            let mut process = 0;
            if window.is_null()
                || unsafe { GetWindowThreadProcessId(window, &mut process) } == 0
                || process != std::process::id()
            {
                return None;
            }
            let client = client_rect(window)?;
            let [left, top, _, _] = client.0;
            let scale = ctx.pixels_per_point();
            let x = left + (anchor.x * scale).round() as i32;
            let y = top + (anchor.y * scale).round() as i32;
            Some(Self {
                window: window as isize,
                client,
                previous: active_clip()?,
                expected: ClipRect([x, y, x + 1, y + 1]),
                observed: None,
            })
        }

        pub(super) fn observe(&mut self) {
            // Winit locks to the position Win32 reports when the grab command runs.
            if self.observed.is_none() && unsafe { GetForegroundWindow() } as isize == self.window {
                self.observed = active_clip().filter(|&clip| self.is_new_lock(clip));
            }
        }

        fn is_new_lock(&self, active: ClipRect) -> bool {
            let [x, y, right, bottom] = active.0;
            let [left, top, client_right, client_bottom] = self.client.0;
            active != self.previous
                && right == x + 1
                && bottom == y + 1
                && (left..client_right).contains(&x)
                && (top..client_bottom).contains(&y)
        }

        fn owns(&self, active: ClipRect) -> bool {
            active == self.observed.unwrap_or(self.expected) && self.is_new_lock(active)
        }

        pub(super) fn release_if_unfocused(&self) {
            // Winit updates its grab state on blur but only calls ClipCursor while focused.
            if unsafe { GetForegroundWindow() } as isize != self.window
                && active_clip().is_some_and(|active| self.owns(active))
            {
                unsafe { ClipCursor(std::ptr::null()) };
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct ClipRect([i32; 4]);

    impl ClipRect {
        fn inside(self, rect: Rect, scale: f32) -> Option<Self> {
            if !rect.is_finite() || !scale.is_finite() || scale <= 0.0 {
                return None;
            }
            let [x, y, right, bottom] = self.0;
            let left = x.saturating_add((rect.min.x * scale).ceil() as i32).max(x);
            let top = y.saturating_add((rect.min.y * scale).ceil() as i32).max(y);
            let right = x
                .saturating_add((rect.max.x * scale).floor() as i32)
                .min(right);
            let bottom = y
                .saturating_add((rect.max.y * scale).floor() as i32)
                .min(bottom);
            (left < right && top < bottom).then_some(Self([left, top, right, bottom]))
        }

        fn native(self) -> RECT {
            let [left, top, right, bottom] = self.0;
            RECT {
                left,
                top,
                right,
                bottom,
            }
        }
    }

    impl From<RECT> for ClipRect {
        fn from(rect: RECT) -> Self {
            Self([rect.left, rect.top, rect.right, rect.bottom])
        }
    }

    fn active_clip() -> Option<ClipRect> {
        let mut active = RECT::default();
        (unsafe { GetClipCursor(&mut active) } != 0).then(|| active.into())
    }

    fn client_rect(window: HWND) -> Option<ClipRect> {
        let mut info = WINDOWINFO {
            cbSize: size_of::<WINDOWINFO>() as u32,
            ..Default::default()
        };
        (unsafe { GetWindowInfo(window, &mut info) } != 0).then(|| info.rcClient.into())
    }

    fn desktop_rect() -> ClipRect {
        unsafe {
            let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
            ClipRect([
                x,
                y,
                x + GetSystemMetrics(SM_CXVIRTUALSCREEN),
                y + GetSystemMetrics(SM_CYVIRTUALSCREEN),
            ])
        }
    }

    #[test]
    fn edit_bounds_scale_inward_and_stay_inside_the_client() {
        use eframe::egui::pos2;
        let client = ClipRect([-857, 24, -325, 378]);
        let viewport = Rect::from_min_max(pos2(12.2, 40.1), pos2(416.2, 410.0));
        assert_eq!(
            client.inside(viewport, 1.25),
            Some(ClipRect([-841, 75, -337, 378]))
        );
        assert_eq!(
            client.inside(viewport.translate(eframe::egui::vec2(600.0, 0.0)), 1.25),
            None
        );
        assert_eq!(client.inside(viewport, f32::NAN), None);
    }

    #[test]
    fn blur_releases_only_the_current_viewport_lock() {
        let adjusted = ClipRect([37, 43, 38, 44]);
        let mut clip = Clip {
            window: 0,
            client: ClipRect([12, 14, 200, 300]),
            previous: ClipRect([0, 0, 1000, 1000]),
            expected: ClipRect([33, 40, 34, 41]),
            observed: None,
        };
        assert!(clip.owns(clip.expected));
        assert!(!clip.owns(adjusted));
        assert!(clip.is_new_lock(adjusted));
        assert!(!clip.is_new_lock(clip.previous));
        assert!(!clip.is_new_lock(ClipRect([4, 4, 5, 5])));
        assert!(!clip.is_new_lock(ClipRect([37, 43, 39, 44])));
        clip.observed = Some(adjusted);
        assert!(clip.owns(adjusted));
        assert!(!clip.owns(clip.expected));
        clip.previous = adjusted;
        assert!(!clip.owns(adjusted));
    }
}
