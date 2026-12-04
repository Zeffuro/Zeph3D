    pub mod visual_pointer_events {
        use super::{NonZeroU64, RuntimeEntity};
        use core::mem::size_of_val;

        #[link(wasm_import_module = "zeph_visual_pointer_events_v1")]
        unsafe extern "C" {
            fn event_at(index: u32, output: *mut u32, output_bytes: usize) -> u32;
        }

        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum Phase {
            Entered,
            Exited,
        }

        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub struct Event {
            pub phase: Phase,
            pub entity: Option<RuntimeEntity>,
        }

        /// Events delivered to this script for the current fixed update.
        pub fn iter() -> impl Iterator<Item = Event> {
            (0..=u32::MAX).map_while(read_event)
        }

        fn read_event(index: u32) -> Option<Event> {
            let mut words = [0; 3];
            if unsafe { event_at(index, words.as_mut_ptr(), size_of_val(&words)) } != 1 {
                return None;
            }
            let [phase, low, high] = words;
            let phase = match phase {
                1 => Phase::Entered,
                2 => Phase::Exited,
                _ => return None,
            };
            let token = u64::from(low) | (u64::from(high) << 32);
            Some(Event {
                phase,
                entity: NonZeroU64::new(token).map(RuntimeEntity),
            })
        }
    }
