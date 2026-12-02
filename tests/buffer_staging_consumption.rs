pub mod common;

use std::{mem::MaybeUninit, num::NonZero};

use common::{
    alloc::system::Tracker,
    buffer::{Local, domain::Capacity},
};
use o3::buffer::{
    Input, Residency as _, View,
    resident::{
        self,
        staging::{self, reserve},
    },
    storage,
    write::{Sink as _, consume::Consume as _},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn preserves_owner_policy() {
    let plan = staging::Plan::new(1, 8).expect("valid staging capacity");
    let layout = staging::Layout::new(1, plan, 0, 12).expect("valid staging layout");
    for shared in [false, true] {
        for capacity in [1, 4] {
            for path in 0..3 {
                Capacity(layout.resident().get())
                    .try_scope(|budget| {
                        let pool = if shared {
                            staging::Pool::try_account(&budget, layout)
                        } else {
                            staging::Pool::try_new(&budget, layout)
                        }
                        .expect("staging pool allocation");
                        let mut source = staging::Buf::try_from(&pool).expect("staging owner");
                        source.try_reserve(capacity).expect("exact reservation");
                        source
                            .write_slice(&b"abcd"[..capacity])
                            .expect("source fits");
                        let before = budget.resident();
                        let pointer = source.as_ref().as_ptr();
                        let (rejected, activity) =
                            Tracker::measure(|| source.try_consume(capacity + 1));
                        assert_eq!(activity, [0; 4]);
                        assert!(matches!(rejected, Err(error)
                        if error.into_parts() == (
                            NonZero::new(capacity + 1).expect("positive excess"), capacity,
                        )));
                        assert_eq!(source.as_ref(), &b"abcd"[..capacity]);
                        assert_eq!(source.as_ref().as_ptr(), pointer);
                        assert_eq!(budget.resident(), before);
                        match path {
                            0 => source.try_consume(capacity).expect("complete prefix"),
                            1 => assert_eq!(source.consume_max(usize::MAX), capacity),
                            _ => {
                                Input::from(&mut source)
                                    .try_prefix::<8>(
                                        0,
                                        NonZero::new(capacity).expect("nonempty source"),
                                    )
                                    .expect("complete prefix")
                                    .commit();
                            }
                        }
                        let released = !shared && capacity > 1;
                        assert!(source.is_empty());
                        assert_eq!(source.resident(), if released { 0 } else { capacity });
                        assert_eq!(budget.resident(), before - usize::from(released) * capacity);
                        source.try_reserve(capacity).expect("empty reservation");
                        let before = budget.resident();
                        let ((), activity) = Tracker::measure(|| {
                            source.try_consume(0).expect("empty prefix");
                            assert_eq!(source.consume_max(0), 0);
                            assert_eq!(source.consume_max(usize::MAX), 0);
                            drop(Input::from(&mut source));
                        });
                        assert_eq!(activity, [0; 4]);
                        assert_eq!(source.resident(), capacity);
                        assert_eq!(budget.resident(), before);
                        source
                            .write_slice(&b"efgh"[..capacity])
                            .expect("restart fits");
                        assert_eq!(source.as_ref(), &b"efgh"[..capacity]);
                    })
                    .expect("resident domain admission");
            }
        }
    }
}

#[test]
fn retains_ranges() {
    use std::num::NonZero;

    use o3::buffer::hold;

    for account in [false, true] {
        for capacity in [4, 8] {
            Capacity(64)
                .try_scope(|budget| {
                    let (retained, pointer) = {
                        let plan = (staging::Plan::new(4, 8)).expect("valid staging capacity");

                        let layout =
                            (staging::Layout::new(1, plan, 1, 8)).expect("valid staging capacity");

                        let created = if account {
                            staging::Pool::try_account(&budget, layout)
                        } else {
                            staging::Pool::try_new(&budget, layout)
                        };
                        let pool = (created).expect("staging pool");
                        let mut source = (staging::Buf::try_from(&pool)).expect("staging buffer");
                        empty(&mut source, &budget);
                        source
                            .try_reserve(capacity)
                            .expect("staging reservation fits");
                        empty(&mut source, &budget);
                        source.write_slice(b"abcd").expect("staging append fits");
                        let pointer = source.as_ref().as_ptr().wrapping_add(2);
                        let mut retained =
                            MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
                        let (result, activity) = Tracker::measure(|| {
                            let view = View::new(&source)
                                .try_get(1..4)
                                .expect("checked source range");
                            let (head, tail) =
                                (view.try_split::<1>()).expect("prefix fits source range");
                            assert_eq!(head, b"b");
                            assert_eq!(tail.as_slice(), b"cd");
                            assert_eq!(tail.as_slice().as_ptr(), pointer);
                            assert!(o3::buffer::Residency::resident(&tail) == capacity);
                            hold::raw::Retain::try_retain(tail, &budget, &mut retained)
                        });
                        assert_eq!(activity, [0; 4]);
                        result.expect("retain checked backing without copying");
                        let retained = unsafe { retained.assume_init() };
                        let (head, tail) = View::new(&source)
                            .try_split::<4>()
                            .expect("split through the source end");
                        assert_eq!(head, b"abcd");
                        assert_eq!(tail.as_slice(), b"");
                        assert!(o3::buffer::Residency::resident(&tail) == 0);
                        let mut output = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
                        let (result, activity) = Tracker::measure(|| {
                            hold::raw::Retain::try_retain(tail, &budget, &mut output)
                        });
                        assert_eq!(activity, [0; 4]);
                        assert!(match result {
                            Ok(()) => unsafe { output.assume_init() }.as_slice().is_empty(),
                            Err(_) => false,
                        });
                        let ((), activity) = Tracker::measure(|| {
                            let selected = Input::from(&mut source)
                                .try_prefix::<1>(0, NonZero::<usize>::MIN)
                                .expect("source-bound partial consumption");
                            assert_eq!(selected.view().as_slice(), b"a");
                            selected.commit();
                            assert_eq!(source.as_ref(), b"bcd");
                            let selected = Input::from(&mut source)
                                .try_prefix::<4>(0, NonZero::<usize>::MIN.saturating_add(2))
                                .expect("source-bound consumption");
                            assert_eq!(selected.view().as_slice(), b"bcd");
                            selected.commit();
                        });
                        assert_eq!(activity, [0; 4]);
                        empty(&mut source, &budget);
                        source.clear();
                        empty(&mut source, &budget);
                        (retained, pointer)
                    };
                    assert_eq!(retained.as_slice(), b"cd");
                    assert_eq!(retained.as_slice().as_ptr(), pointer);
                    assert_eq!(retained.resident(), capacity);
                })
                .expect("resident test domain must admit its budget");
        }
    }
}

fn empty<'d>(source: &staging::Buf<'d>, budget: &resident::Budget<'d>) {
    use o3::buffer::hold;

    let before = budget.resident();
    let ((), activity) = Tracker::measure(|| {
        let view = View::new(source);
        assert!(view.is_empty());
        assert_eq!(view.resident(), 0);
        let mut retained = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        hold::raw::Retain::try_retain(view, budget, &mut retained).expect("empty retention");
        let retained = unsafe { retained.assume_init() };
        assert!(retained.is_empty());
        assert_eq!(retained.resident(), 0);
    });
    assert_eq!(activity, [0; 4]);
    assert_eq!(budget.resident(), before);
}

#[test]
fn restarts_local_storage() {
    let fixture = Local::try_new().expect("local staging geometry");
    Capacity(fixture.0.resident().get())
        .try_scope(|budget| {
            let mut source = fixture.try_buf(&budget).expect("local staging fixture");
            assert_eq!(source.consume_max(4), 4);
            assert_eq!(source.resident(), 0);
            empty(&mut source, &budget);
            for result in [
                Tracker::fail_after(0, || source.write_slice(b"e")),
                Tracker::fail_after(0, || source.try_grow()),
            ] {
                assert!(matches!(
                    result,
                    Err(reserve::Error::Resident(resident::AllocError::Exhausted(_)))
                ));
                assert_eq!(source.resident(), 0);
                assert_eq!(budget.resident(), 1);
                empty(&mut source, &budget);
            }
            source.try_reserve(4).expect("staging reservation fits");
            assert_eq!(source.resident(), 4);
            empty(&mut source, &budget);
            source.write_slice(b"efgh").expect("staging append fits");
            assert_eq!(source.as_ref(), b"efgh");
        })
        .expect("resident test domain must admit its budget");
}
