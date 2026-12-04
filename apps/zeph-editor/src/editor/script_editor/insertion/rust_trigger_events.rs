    pub mod trigger_events {
        use super::{NonZeroU64, RuntimeEntity};
        use core::mem::size_of_val;

        #[link(wasm_import_module = "zeph_trigger_events_v1")]
        unsafe extern "C" {
            fn event_at(index: u32, output: *mut u32, output_bytes: usize) -> u32;
            fn read_trigger_id(index: u32, output: *mut u8, capacity: usize) -> i32;
        }

        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum Phase {
            Entered,
            Exited,
            Interacted,
        }

        #[derive(Clone, Debug)]
        pub struct Event {
            pub phase: Phase,
            pub trigger_entity: Option<RuntimeEntity>,
            pub actor: Option<RuntimeEntity>,
            id: [u8; 64],
            id_len: Option<usize>,
        }

        impl Event {
            /// The authored trigger ID, when the event has one.
            pub fn trigger_id(&self) -> Option<&str> {
                core::str::from_utf8(&self.id[..self.id_len?]).ok()
            }
        }

        /// Events delivered to this script for the current fixed update.
        pub fn iter() -> impl Iterator<Item = Event> {
            (0..=u32::MAX).map_while(read_event)
        }

        fn read_event(index: u32) -> Option<Event> {
            let mut words = [0; 5];
            if unsafe { event_at(index, words.as_mut_ptr(), size_of_val(&words)) } != 1 {
                return None;
            }
            let [phase, trigger_lo, trigger_hi, actor_lo, actor_hi] = words;
            let phase = match phase {
                1 => Phase::Entered,
                2 => Phase::Exited,
                3 => Phase::Interacted,
                _ => return None,
            };
            let handle = |low, high| {
                NonZeroU64::new(u64::from(low) | (u64::from(high) << 32)).map(RuntimeEntity)
            };
            let mut id = [0; 64];
            let len = unsafe { read_trigger_id(index, id.as_mut_ptr(), id.len()) };
            Some(Event {
                phase,
                trigger_entity: handle(trigger_lo, trigger_hi),
                actor: handle(actor_lo, actor_hi),
                id,
                id_len: usize::try_from(len).ok().filter(|&len| len <= id.len()),
            })
        }
    }
