use o3::mem::slot;
use std::{mem::MaybeUninit, num::NonZero};

use crate::common::{
    alloc::system::Tracker,
    buffer::{Destination, Local, domain::Capacity},
};
use o3::buffer::{
    Residency as _, View,
    raw::Input,
    resident::{
        self,
        staging::{self, reserve},
    },
    storage,
    write::{Sink as _, consume::Consume as _},
};

#[test]
fn preserves_owner_policy() {
    let fixture = Local::try_new().expect("staging layout");
    for shared in [false, true] {
        Capacity(fixture.0.resident().get()).scope(|budget| {
            let pool = fixture.try_pool(budget.any(), shared).expect("pool");
            for capacity in [1, 4] {
                let input = &b"abcd"[..capacity];
                for path in 0..3 {
                    let mut source = staging::Buf::try_from(&pool).expect("staging owner");
                    source.try_reserve(capacity).expect("exact reservation");
                    source.write_slice(input).expect("source fits");
                    let before = budget.resident();
                    if path == 0 {
                        let pointer = source.as_ref().as_ptr();
                        let rejected = Tracker::assert_idle(|| source.try_consume(capacity + 1));
                        Capacity(capacity).rejects(rejected, capacity + 1);
                        assert_eq!(source.as_ref(), input);
                        assert_eq!(source.as_ref().as_ptr(), pointer);
                        assert_eq!(budget.resident(), before);
                    }
                    match path {
                        0 => source.try_consume(capacity).expect("complete prefix"),
                        1 => assert_eq!(source.consume_max(usize::MAX), capacity),
                        _ => {
                            let start = capacity - 1;
                            let selected = Input::from(&mut source)
                                .try_prefix::<8>(
                                    start,
                                    NonZero::new(capacity).expect("nonempty source"),
                                )
                                .expect("complete prefix");
                            assert_eq!(selected.view().as_slice(), &input[start..]);
                            selected.commit();
                        }
                    }
                    let released = !shared && capacity > 1;
                    assert!(source.is_empty());
                    assert_eq!(source.resident(), if released { 0 } else { capacity });
                    assert_eq!(budget.resident(), before - usize::from(released) * capacity);
                    source.try_reserve(capacity).expect("empty reservation");
                    let before = budget.resident();
                    Tracker::assert_idle(|| {
                        source.try_consume(0).expect("empty prefix");
                        assert_eq!(source.consume_max(0), 0);
                        assert_eq!(source.consume_max(usize::MAX), 0);
                        drop(Input::from(&mut source));
                    });
                    assert_eq!(source.resident(), capacity);
                    assert_eq!(budget.resident(), before);
                    source
                        .write_slice(&b"efgh"[..capacity])
                        .expect("restart fits");
                    assert_eq!(source.as_ref(), &b"efgh"[..capacity]);
                }
            }
        });
    }
}

#[test]
fn retains_ranges() {
    use o3::buffer::hold;

    let plan = staging::Plan::new(4, 8).expect("plan");
    let fixture = Local(staging::Layout::new(1, plan, 1, 8).expect("layout"));
    for account in [false, true] {
        for capacity in [4, 8] {
            for (input, start) in [(b"body", 0), (b"abcd", 2)] {
                Capacity(64).scope(|budget| {
                    let pool = fixture.try_pool(budget.any(), account).expect("pool");
                    let mut source = staging::Buf::try_from(&pool).expect("buffer");
                    if start != 0 {
                        empty(&source, budget);
                    }
                    source.try_reserve(capacity).expect("capacity");
                    if start != 0 {
                        empty(&source, budget);
                    }
                    source.write_slice(input).expect("payload");
                    let pointer = source.as_ref().as_ptr().wrapping_add(start);
                    let view = View::new(&source);
                    let retained = Tracker::assert_idle(|| {
                        let selected = if start == 0 {
                            view
                        } else {
                            let range = view.try_get(1..4).expect("range");
                            let tail = range.get(1..range.len()).expect("nested");
                            assert_eq!(&range.as_slice()[..1], b"b");
                            assert_eq!(tail.as_slice(), b"cd");
                            assert_eq!(tail.as_slice().as_ptr(), pointer);
                            assert_eq!(tail.resident(), capacity);
                            tail
                        };
                        Destination::uninit()
                            .try_retain(selected, budget)
                            .expect("retain")
                            .into_inner()
                    });
                    assert_eq!(retained.as_ref().as_ptr(), pointer);
                    if start != 0 {
                        let tail = view.get(4..view.len()).expect("end");
                        assert_eq!(view.as_slice(), b"abcd");
                        assert!(tail.as_slice().is_empty());
                        assert_eq!(tail.resident(), 0);
                        let mut out = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
                        let hot = Tracker::begin();
                        {
                            let empty = hold::raw::Retain::try_retain(
                                tail,
                                budget,
                                slot::Vacant::new(&mut out),
                            )
                            .expect("empty tail")
                            .into_inner();
                            assert!(empty.as_ref().is_empty());
                        }
                        let first = Input::from(&mut source)
                            .try_prefix::<1>(0, NonZero::<usize>::MIN)
                            .expect("first");
                        assert_eq!(first.view().as_slice(), b"a");
                        first.commit();
                        assert_eq!(source.as_ref(), b"bcd");
                        let last = Input::from(&mut source)
                            .try_prefix::<4>(0, NonZero::<usize>::MIN.saturating_add(2))
                            .expect("rest");
                        assert_eq!(last.view().as_slice(), b"bcd");
                        last.commit();
                        hot.finish().assert_idle();
                        empty(&source, budget);
                    }
                    source.clear();
                    if start != 0 {
                        empty(&source, budget);
                    }
                    drop(source);
                    drop(pool);
                    assert_eq!(retained.as_ref(), &input[start..]);
                    assert_eq!(retained.as_ref().as_ptr(), pointer);
                    assert_eq!(retained.resident(), capacity);
                    drop(retained);
                    assert_eq!(budget.resident(), 0);
                });
            }
        }
    }
}

fn empty<'d>(source: &staging::Buf<'d, ()>, budget: resident::Budget<'d, ()>) {
    let before = budget.resident();
    Tracker::assert_idle(|| {
        let view = View::new(source);
        assert!(view.is_empty());
        assert_eq!(view.resident(), 0);
        let retained = Destination::uninit()
            .try_retain(view, budget)
            .expect("empty retention")
            .into_inner();
        assert!(retained.is_empty());
        assert_eq!(retained.resident(), 0);
    });
    assert_eq!(budget.resident(), before);
}

#[test]
fn restarts_local_storage() {
    let fixture = Local::try_new().expect("local staging geometry");
    Capacity(fixture.0.resident().get()).scope(|budget| {
        let mut source = fixture.try_buf(budget).expect("local staging fixture");
        assert_eq!(source.consume_max(4), 4);
        assert_eq!(source.resident(), 0);
        empty(&source, budget);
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
            empty(&source, budget);
        }
        source.try_reserve(4).expect("staging reservation fits");
        assert_eq!(source.resident(), 4);
        empty(&source, budget);
        source.write_slice(b"efgh").expect("staging append fits");
        assert_eq!(source.as_ref(), b"efgh");
    });
}
