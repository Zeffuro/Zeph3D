#![cfg(windows)]

use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_MOUSEMOVE};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    platform::windows::EventLoopBuilderExtWindows,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::{Window, WindowId},
};

#[derive(Default)]
struct PointerTrace {
    window: Option<Window>,
    positions: Vec<Option<i32>>,
}

impl ApplicationHandler for PointerTrace {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let attributes = Window::default_attributes()
            .with_visible(false)
            .with_active(false);
        let window = events.create_window(attributes).unwrap();
        let RawWindowHandle::Win32(handle) = window.window_handle().unwrap().as_raw() else {
            unreachable!()
        };
        let hwnd = handle.hwnd.get() as _;
        self.window = Some(window);
        const WM_MOUSELEAVE: u32 = 0x02a3;
        // Dispatch synchronously to this hidden window before the OS can schedule a leave.
        unsafe {
            SendMessageW(hwnd, WM_MOUSEMOVE, 0, (20 << 16) | 30);
            SendMessageW(hwnd, WM_MOUSEMOVE, 0, (20 << 16) | 30);
            SendMessageW(hwnd, WM_MOUSELEAVE, 0, 0);
            SendMessageW(hwnd, WM_MOUSEMOVE, 0, (20 << 16) | 30);
            SendMessageW(hwnd, WM_MOUSEMOVE, 0, (20 << 16) | 31);
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.positions.push(Some(position.x as i32));
                if position.x == 31.0 {
                    events.exit();
                }
            }
            WindowEvent::CursorLeft { .. } => self.positions.push(None),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        events.exit();
    }
}

#[test]
fn pointer_reentry_reports_the_same_pixel_once() {
    let events = EventLoop::builder().with_any_thread(true).build().unwrap();
    events.set_control_flow(ControlFlow::Poll);
    let mut trace = PointerTrace::default();
    events.run_app(&mut trace).unwrap();
    assert_eq!(trace.positions, [Some(30), None, Some(30), Some(31)]);
}
