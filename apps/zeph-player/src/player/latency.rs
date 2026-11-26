use std::{cell::Cell, ffi::c_void, rc::Rc};

use winit::{event_loop::EventLoopBuilder, platform::windows::EventLoopBuilderExtWindows};
use zeph_rhi::LatencyInput;

const WM_LBUTTONDOWN: u32 = 0x0201;

#[derive(Clone, Default)]
pub(super) struct Messages(Rc<State>);

#[derive(Default)]
struct State {
    ping_message: Cell<Option<u32>>,
    ping: Cell<bool>,
    flash: Cell<bool>,
}

#[repr(C)]
struct MessagePrefix {
    hwnd: *mut c_void,
    message: u32,
}

impl Messages {
    pub(super) fn install(&self, builder: &mut EventLoopBuilder<()>) {
        let state = self.0.clone();
        builder.with_msg_hook(move |message| {
            if let Some(ping) = state.ping_message.get() {
                // winit passes a Win32 MSG. Only the HWND and message fields are needed here.
                let message = unsafe { (*message.cast::<MessagePrefix>()).message };
                if message == ping {
                    state.ping.set(true);
                } else if message == WM_LBUTTONDOWN {
                    state.flash.set(true);
                }
            }
            false
        });
    }

    pub(super) fn set_ping_message(&self, message: Option<u32>) {
        self.0.ping_message.set(message);
    }

    pub(super) fn take(&self) -> LatencyInput {
        LatencyInput {
            ping: self.0.ping.replace(false),
            flash: self.0.flash.replace(false),
        }
    }
}
