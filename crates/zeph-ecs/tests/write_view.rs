use std::panic::{AssertUnwindSafe, catch_unwind};

use zeph_ecs::{EntityError, World, WriteQuery};

#[test]
fn scoped_write_borrow_releases_on_unwind_and_refreshes_for_another_world() {
    let mut query = WriteQuery::<u32>::default();
    let mut first = World::new();
    let a = first.spawn((1_u32, true));
    let b = first.spawn((2_u32,));
    let shared = first.shared_access();
    let conflict = catch_unwind(AssertUnwindSafe(|| {
        shared.with_write_view(&mut query, |mut view| {
            *view.get_mut(a).unwrap() += 10;
            *shared.get_mut::<bool>(a).unwrap() = false;
            let _read = shared.get::<u32>(b).unwrap();
        });
    }));
    assert!(conflict.is_err());
    assert_eq!(*shared.get::<u32>(a).unwrap(), 11);
    assert!(!*shared.get::<bool>(a).unwrap());
    assert_eq!(*shared.get::<u32>(b).unwrap(), 2);

    let mut second = World::new();
    let c = second.spawn((3_u32,));
    second.spawn((true,));
    second
        .shared_access()
        .with_write_view(&mut query, |mut view| {
            assert_eq!(view.get_mut(a), Err(EntityError::ForeignWorld(a)));
            *view.get_mut(c).unwrap() += 20;
        });
    assert_eq!(*second.get::<u32>(c).unwrap(), 23);
    assert_eq!(*first.get::<u32>(a).unwrap(), 11);
}
