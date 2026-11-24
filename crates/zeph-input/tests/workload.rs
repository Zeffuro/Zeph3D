use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    hint::black_box,
    time::Instant,
};
use zeph_input::{
    Action, ActionMap, Control, Device, DeviceKind, Event, GamepadControl, Key, Modifiers, Router,
    TouchControl,
};

thread_local! {
    static ALLOCATIONS: Cell<Option<usize>> = const { Cell::new(None) };
}

struct AllocationTracker;

#[global_allocator]
static ALLOCATOR: AllocationTracker = AllocationTracker;

unsafe impl GlobalAlloc for AllocationTracker {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_allocation();
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record_allocation();
        unsafe { System.realloc(pointer, layout, size) }
    }
}

fn record_allocation() {
    let _ = ALLOCATIONS.try_with(|count| {
        if let Some(value) = count.get() {
            count.set(Some(value + 1));
        }
    });
}

#[test]
fn fixed_action_resolution_workload() {
    const TICKS: usize = 20_000;
    const PLAYERS: u8 = 4;
    let map = ActionMap::default();
    let mut router = Router::new(&map).unwrap();
    let mut devices = Vec::new();
    for player in 0..PLAYERS {
        for (kind, control) in [
            (DeviceKind::Keyboard, Control::Keyboard(Key::W)),
            (DeviceKind::Gamepad, Control::Gamepad(GamepadControl::Left)),
            (DeviceKind::Touch, Control::Touch(TouchControl::Reset)),
        ] {
            let device = Device { kind, id: player };
            router.event(Event::Assign { device, player }).unwrap();
            devices.push((device, control));
        }
    }
    let run_tick = |router: &mut Router| {
        for pressed in [true, false] {
            for &(device, control) in &devices {
                router
                    .event(black_box(Event::Button {
                        device,
                        control,
                        pressed,
                        modifiers: Modifiers::default(),
                    }))
                    .unwrap();
            }
        }
        black_box(router.next_tick())
    };
    for _ in 0..512 {
        run_tick(&mut router);
    }
    let mut samples = vec![0; TICKS];
    ALLOCATIONS.with(|count| count.set(Some(0)));
    for nanoseconds in &mut samples {
        let start = Instant::now();
        run_tick(&mut router);
        *nanoseconds = start.elapsed().as_nanos();
    }
    let allocations = ALLOCATIONS.with(|count| count.take().unwrap());
    samples.sort_unstable();
    let frame = run_tick(&mut router);
    for actions in frame.players {
        assert_eq!(actions.movement(), [-1.0, -1.0]);
        assert!(actions.pressed(Action::Reset));
        assert!(actions.released(Action::Reset));
    }
    println!(
        "{TICKS} ticks, {PLAYERS} players, {} devices, {} actions, {} bindings, {} button events per tick: median={}ns p95={}ns allocations={allocations}",
        devices.len(),
        Action::ALL.len(),
        map.bindings.len(),
        2 * devices.len(),
        samples[TICKS / 2],
        samples[TICKS * 95 / 100],
    );
    assert_eq!(allocations, 0);
}
