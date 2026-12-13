pub mod common;

use std::{mem::MaybeUninit, num::NonZero, ops::ControlFlow};

use common::{
    alloc::system::Tracker,
    buffer::{Local, domain::Capacity},
};
use o3::base::cell::region;
use o3::buffer::{
    Residency as _, View,
    hold::{self, limits::Bound, raw::Retain as _},
    raw::Policy as _,
    resident::{
        self,
        staging::{self, reserve},
    },
    storage,
    write::{Sink as _, consume::Consume as _},
};
use o3::mem::{self, slot};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn accounted_geometry() {
    Capacity(4096).scope(|budget| {
        let planned =
            staging::Plan::new(17, 17).and_then(|plan| staging::Layout::new(1, plan, 2, 0));
        let layout = (planned).expect("valid staging capacity");
        let last = {
            let retained;
            let bytes;
            let owner = {
                let mut window;
                let closed = {
                    let (created, build) =
                        Tracker::activity(|| staging::Pool::try_new(budget.any(), layout));
                    let pool = (created).expect("charged staging allocation");
                    assert_eq!(build.allocations, 2);
                    window = (staging::Buf::try_from(&pool))
                        .expect("the receive owner must be retained");
                    window
                        .write_slice(b"retained")
                        .as_ref()
                        .expect("required fixture outcome");
                    bytes = (32 + 3 * 16 + 24 + 2 * 24 + 3 * 17_usize).next_multiple_of(8);
                    assert_eq!(build.allocated_bytes, bytes + 32);
                    assert_eq!(budget.resident(), 51);
                    let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
                    drop(
                        staging::Buf::try_retain(
                            View::new(&window),
                            budget,
                            slot::Vacant::new(&mut held),
                        )
                        .expect("first account")
                        .into_inner(),
                    );
                    let (result, hot) = Tracker::activity(|| {
                        staging::Buf::try_retain(
                            View::new(&window),
                            budget,
                            slot::Vacant::new(&mut held),
                        )
                    });
                    retained = result
                        .expect("the account must retain its original slot")
                        .into_inner();
                    hot.assert_idle();
                    assert_eq!(retained.as_ref().as_ptr(), window.as_ref().as_ptr());
                    {
                        let mut other = staging::Buf::try_from(&pool).expect("second slot");
                        other.write_slice(b"x").expect("second payload");
                        let mut second =
                            MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
                        let second = match staging::Buf::try_share(
                            View::new(&other),
                            budget,
                            Bound::new(85),
                            slot::Vacant::new(&mut second),
                        )
                        .expect("fresh entry after recycled entry")
                        {
                            ControlFlow::Continue(second) => second.into_inner(),
                            ControlFlow::Break(_) => panic!("declined"),
                        };
                        assert_eq!(second.as_ref().as_ptr(), other.as_ref().as_ptr());
                        assert_eq!(budget.resident(), 85);
                    }
                    assert_eq!(budget.resident(), 68);
                    Tracker::begin()
                };
                closed.finish().assert_idle();
                Tracker::begin()
            };
            let owner = owner.finish();
            assert_eq!(owner.allocations, 0);
            assert_eq!(owner.deallocations, 1);
            assert_eq!(owner.deallocated_bytes, 32);
            assert_eq!(retained.as_ref(), b"retained");
            assert_eq!(budget.resident(), 68);
            (Tracker::begin(), bytes)
        };
        let (last, bytes) = last;
        let last = last.finish();
        assert_eq!(last.allocations, 0);
        assert_eq!(last.deallocations, 1);
        assert_eq!(last.deallocated_bytes, bytes);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn staging_accounts() {
    let plan = staging::Plan::new(4, 4).expect("staging capacity");
    let layout = staging::Layout::new(1, plan, 1, 0).expect("staging layout");
    let mut domains = [const { resident::Domain::new() }; 3];
    region::Seed::scope(&mut domains, |seed, [storage, retained, foreign]| {
        let (seed, store) = seed.split();
        let (seed, other) = seed.split();
        let storage = storage
            .try_budget(layout.resident().get(), store)
            .expect("storage budget")
            .any();
        let retained = retained.try_budget(8, seed).expect("retained budget");
        let foreign = foreign.try_budget(4, other).expect("foreign budget");
        let pool = staging::Pool::try_account(storage, layout).expect("staging pool");
        let mut source = staging::Buf::try_from(&pool).expect("staging owner");
        source.write_slice(b"abcd").expect("first backing");
        let view = View::new(&source);
        let mut first = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        assert!(
            staging::Buf::try_share(view, retained, Bound::new(3), slot::Vacant::new(&mut first))
                .expect("fresh cap")
                .is_break()
        );
        {
            let _charge = retained.any().try_charge(5).expect("competing charge");
            assert!(matches!(
                staging::Buf::try_share(view, retained, Bound::new(9), slot::Vacant::new(&mut first))
                    .map_err(mem::Rejected::discard),
                Err(hold::Error::Resident(resident::AllocError::Budget(error)))
                    if error.into_parts() == (NonZero::<usize>::MIN.saturating_add(3), 3)
            ));
            assert_eq!(retained.resident(), 5);
        }
        let (first, hot) = Tracker::activity(|| {
            match staging::Buf::try_share(
                view,
                retained,
                Bound::new(4),
                slot::Vacant::new(&mut first),
            )
            .expect("fresh account")
            {
                ControlFlow::Continue(first) => first,
                ControlFlow::Break(_) => panic!("admitted"),
            }
        });
        let first = first.into_inner();
        hot.assert_idle();
        let mut reuse = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        let (reuse, hot) = Tracker::activity(|| {
            match staging::Buf::try_share(
                view,
                retained,
                Bound::new(4),
                slot::Vacant::new(&mut reuse),
            )
            .expect("same account")
            {
                ControlFlow::Continue(reuse) => reuse,
                ControlFlow::Break(_) => panic!("reused"),
            }
        });
        let reuse = reuse.into_inner();
        hot.assert_idle();
        assert_eq!(retained.resident(), 4);
        assert_eq!(reuse.as_ref().as_ptr(), source.as_ref().as_ptr());
        let mut unused = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        assert!(
            staging::Buf::try_share(
                view,
                retained,
                Bound::new(3),
                slot::Vacant::new(&mut unused)
            )
            .expect("occupied cap")
            .is_break()
        );
        let (declined, hot) = Tracker::activity(|| {
            <[u8]>::try_share(
                View::new(source.as_ref()),
                foreign.any(),
                Bound::new(4),
                slot::Vacant::new(&mut unused),
            )
        });
        assert!(declined.expect("foreign account").is_break());
        hot.assert_idle();
        drop(reuse);
        source.try_consume(2).expect("consumed prefix");
        source.write_slice(b"ef").expect("second backing");
        assert_eq!(first.as_ref(), b"abcd");
        let view = View::new(&source);
        let (declined, hot) = Tracker::activity(|| {
            staging::Buf::try_share(
                view,
                retained,
                Bound::new(8),
                slot::Vacant::new(&mut unused),
            )
        });
        assert!(declined.expect("full account table").is_break());
        hot.assert_idle();
        let mut copy = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        let (result, allocs) = Tracker::counts(|| {
            staging::Buf::try_retain(view, retained, slot::Vacant::new(&mut copy))
        });
        let copy = result.expect("mandatory copy fallback").into_inner();
        assert_eq!(allocs, [1, 0]);
        assert_eq!(copy.as_ref(), b"cdef");
        assert_ne!(copy.as_ref().as_ptr(), source.as_ref().as_ptr());
        assert_eq!(retained.resident(), 8);
        drop(copy);
        drop(first);
        assert_eq!(retained.resident(), 0);
        let mut last = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        let (result, hot) = Tracker::activity(|| {
            staging::Buf::try_share(view, retained, Bound::new(4), slot::Vacant::new(&mut last))
        });
        let last = match result.expect("released account") {
            ControlFlow::Continue(last) => last.into_inner(),
            ControlFlow::Break(_) => panic!("readmitted"),
        };
        hot.assert_idle();
        assert_eq!(last.as_ref().as_ptr(), source.as_ref().as_ptr());
        drop(last);
        assert_eq!(retained.resident(), 0);
    });
}

#[test]
fn preserves_numeric_bounds() {
    let max = u32::MAX as usize;
    for (warm, limit) in [(1, 1), (1, max), (max - 1, max), (max, max)] {
        let (created, counts) = Tracker::activity(|| staging::Plan::new(warm, limit));
        let plan = (created).expect("valid staging capacity");

        counts.assert_idle();
        assert_eq!(plan.warm().get() as usize, warm);
        assert_eq!(plan.ceiling().get() as usize, limit);
    }
    assert!(matches!(
        staging::Plan::new(0, 0),
        Err(staging::Error::ZeroWarm)
    ));
    for (warm, limit) in [(1, 0), (2, 1)] {
        let rejected = staging::Plan::new(warm, limit);
        assert!(matches!(rejected,
        Err(staging::Error::WarmTooHigh { warm: actual, limit: ceiling })
                if actual.get() == warm && ceiling == limit));
    }
    if let Some(large) = max.checked_add(1) {
        let rejected = staging::Plan::new(large, large);
        assert!(
            matches!(rejected, Err(staging::Error::LimitTooWide { limit }) if limit.get() == large)
        );
    }
}

#[test]
fn accounted_growth() {
    let plan = staging::Plan::new(16_384, 131_072).expect("staging capacity");
    let layout = staging::Layout::new(1, plan, 7, 131_050).expect("staging layout");
    Capacity(layout.resident().get()).scope(|budget| {
        let budget = budget.any();
        let pool = staging::Pool::<()>::try_account(budget, layout).expect("staging pool");
        let mut source = staging::Buf::try_from(&pool).expect("staging owner");
        source
            .try_reserve(131_058)
            .expect("previous frame capacity");
        source.write_slice(b"1234567").expect("next frame header");
        assert_eq!(budget.available(), 131_064);
        let pointer = source.as_ref().as_ptr();
        let ((result, allocs), resizes) =
            Tracker::resizes(|| Tracker::counts(|| source.try_reserve(131_072)));
        result.expect("unique backing grows by its delta");
        assert_eq!((allocs, resizes), ([1, 1], 0));
        assert_ne!(source.as_ref().as_ptr(), pointer);
        assert_eq!(source.as_ref(), b"1234567");
        assert_eq!(source.resident(), 131_072);
        assert_eq!(budget.resident(), 262_144);
    });
}

#[test]
fn growth_owners() {
    let plan = staging::Plan::new(4, 16).expect("staging capacity");
    let layout = staging::Layout::new(1, plan, 1, 0).expect("staging layout");
    for append in [false, true] {
        let mut domains = [const { resident::Domain::new() }; 3];
        region::Seed::scope(&mut domains, |seed, [storage, retained, copied]| {
            let (seed, store) = seed.split();
            let (seed, copy) = seed.split();
            let budget = storage
                .try_budget(layout.resident().get(), store)
                .expect("storage budget")
                .any();
            let retained = retained.try_budget(16, seed).expect("retained budget");
            let copied = copied.try_budget(5, copy).expect("copy budget");
            let pool = staging::Pool::try_account(budget, layout).expect("staging pool");
            let mut source = staging::Buf::try_from(&pool).expect("staging owner");
            source.try_reserve(12).expect("initial backing");
            source.write_slice(b"abcdefg").expect("initialized prefix");
            source.try_consume(2).expect("consumed prefix");
            let pointer = source.as_ref().as_ptr();
            let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
            let held = staging::Buf::try_retain(
                View::new(&source),
                retained,
                slot::Vacant::new(&mut held),
            )
            .expect("retained suffix")
            .into_inner();
            let mut copy = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
            let copy = <[u8]>::try_retain(
                View::new(source.as_ref()),
                copied.any(),
                slot::Vacant::new(&mut copy),
            )
            .expect("foreign budget copy")
            .into_inner();
            assert_eq!(copy.as_ref(), b"cdefg");
            assert_ne!(copy.as_ref().as_ptr(), pointer);
            assert_eq!(copied.resident(), 5);
            drop(copy);
            assert_eq!(copied.resident(), 0);
            let grow = |source: &mut staging::Buf<'_, ()>| {
                if append {
                    source.write_slices([&b"ABCDE"[..], &[], &b"FGHIJK"[..]])
                } else {
                    source.try_reserve(16)
                }
            };
            assert!(matches!(
                grow(&mut source),
                Err(reserve::Error::Resident(resident::AllocError::Budget(_)))
                    | Err(reserve::Error::Spill {
                        error: resident::AllocError::Budget(_),
                        ..
                    })
            ));
            assert_eq!(held.as_ref(), b"cdefg");
            assert_eq!(retained.resident(), 12);
            drop(held);
            let failed = Tracker::fail_after(0, || grow(&mut source));
            assert!(matches!(
                failed,
                Err(reserve::Error::Resident(resident::AllocError::Exhausted(_)))
                    | Err(reserve::Error::Spill {
                        error: resident::AllocError::Exhausted(_),
                        ..
                    })
            ));
            assert_eq!(source.as_ref(), b"cdefg");
            assert_eq!(source.as_ref().as_ptr(), pointer);
            assert_eq!(budget.resident(), 20);
            grow(&mut source).expect("unique backing growth");
            assert_ne!(source.as_ref().as_ptr(), pointer);
            let expected: &[u8] = if append {
                b"cdefgABCDEFGHIJK"
            } else {
                b"cdefg"
            };
            let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
            let held = staging::Buf::try_retain(
                View::new(&source),
                retained,
                slot::Vacant::new(&mut held),
            )
            .expect("relocated account")
            .into_inner();
            drop(source);
            drop(pool);
            assert_eq!(held.as_ref(), expected);
            assert_eq!(budget.resident(), 16);
            assert_eq!(retained.resident(), 16);
            drop(held);
            assert_eq!(budget.resident(), 0);
            assert_eq!(retained.resident(), 0);
        });
    }
}

#[test]
fn empty_retry() {
    let plan = staging::Plan::new(4, 16).expect("staging capacity");
    let layout = staging::Layout::new(1, plan, 1, 0).expect("staging layout");
    let mut domains = [resident::Domain::new(), resident::Domain::new()];
    region::Seed::scope(&mut domains, |seed, [storage, retained]| {
        let (seed, store) = seed.split();
        let budget = storage
            .try_budget(layout.resident().get(), store)
            .expect("storage budget")
            .any();
        let retained = retained.try_budget(16, seed).expect("retained budget");
        let pool = staging::Pool::try_account(budget, layout).expect("staging pool");
        let mut source = staging::Buf::try_from(&pool).expect("staging owner");
        source.try_reserve(12).expect("initial backing");
        source.write_slice(b"abcd").expect("initialized prefix");
        let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        let held =
            staging::Buf::try_retain(View::new(&source), retained, slot::Vacant::new(&mut held))
                .expect("retained input")
                .into_inner();
        source.try_consume(4).expect("complete input");
        assert!(matches!(
            source.try_reserve(16),
            Err(reserve::Error::Resident(resident::AllocError::Budget(_)))
        ));
        assert_eq!(source.resident(), 0);
        assert_eq!(held.as_ref(), b"abcd");
        assert_eq!(budget.resident(), 20);
        drop(held);
        assert_eq!(budget.resident(), 8);
        assert_eq!(retained.resident(), 0);
        source
            .try_reserve(16)
            .expect("released backing funds retry");
    });
}

#[test]
fn empty_budget_error() {
    let plan = staging::Plan::new(4, 16).expect("staging capacity");
    let layout = staging::Layout::new(1, plan, 1, 0).expect("staging layout");
    for charged in [false, true] {
        Capacity(layout.resident().get()).scope(|budget| {
            let budget = budget.any();
            let pool = if charged {
                staging::Pool::<()>::try_account(budget, layout)
            } else {
                staging::Pool::try_new(budget, layout)
            }
            .expect("staging pool");
            let mut source = staging::Buf::try_from(&pool).expect("staging owner");
            source.try_reserve(12).expect("initial backing");
            let blocker = budget
                .try_charge(budget.available())
                .expect("remaining credit");
            let (result, allocs) = Tracker::count(|| source.try_reserve(16));
            assert!(matches!(result,
                Err(reserve::Error::Resident(resident::AllocError::Budget(error))) if {
                    let (required, available) = error.into_parts();
                    (required.get(), available) == (4, 0)
                }
            ));
            assert_eq!((allocs, source.resident(), budget.resident()), (0, 0, 12));
            drop(blocker);
            source.try_reserve(16).expect("retry after credit returns");
        });
    }
}

#[test]
fn preserves_growth() {
    let plan = (staging::Plan::new(3, 13)).expect("valid staging capacity");

    let layout = (staging::Layout::new(1, plan, 0, 13)).expect("valid staging capacity");

    for (shared, grow) in [(false, false), (false, true), (true, false), (true, true)] {
        Capacity(layout.resident().get()).scope(|budget| {
            let budget = budget.any();
            let created = if shared {
                staging::Pool::<()>::try_account(budget, layout)
            } else {
                staging::Pool::try_new(budget, layout)
            };
            let pool = (created).expect("staging pool allocation");
            let mut buf = (staging::Buf::try_from(&pool)).expect("staging pool reference");
            let (rejected, activity) = Tracker::activity(|| {
                buf.try_reserve(0).expect("empty reservation");
                buf.write_slice(b"").expect("empty append");
                buf.try_reserve(14)
            });
            assert!(matches!(rejected, Err(reserve::Error::Capacity(error))
                    if error.into_parts() == (NonZero::<usize>::MIN.saturating_add(13), 13)));
            activity.assert_idle();
            assert_eq!(buf.resident(), 0);
            let failed = Tracker::fail_after(0, || buf.try_reserve(13));
            assert!(matches!(
                failed,
                Err(reserve::Error::Resident(resident::AllocError::Exhausted(_)))
            ));
            assert_eq!(buf.resident(), 0);
            assert_eq!(budget.resident(), 3);

            Tracker::assert_idle(|| {
                for _ in 0..32 {
                    buf.try_grow().expect("staging growth fits");
                    buf.write_slice(b"abc").expect("staging append fits");
                    assert_eq!(buf.as_ref(), b"abc");
                    assert_eq!(buf.consume_max(3), 3);
                }
            });

            for (len, capacity) in [(1, 3), (3, 3), (4, 6), (6, 6), (9, 12), (12, 12), (13, 13)] {
                if grow {
                    let pointer = buf.as_ref().as_ptr();
                    let charge = budget.resident();
                    let spare = buf.spare();
                    buf.try_grow()
                        .expect("staging growth reaches the next capacity");
                    if spare != 0 {
                        assert_eq!(buf.as_ref().as_ptr(), pointer);
                        assert_eq!(budget.resident(), charge);
                    }
                }
                buf.write_slice(&b"abcdefghijklm"[buf.remaining()..len])
                    .expect("staging append fits");
                assert_eq!(buf.as_ref(), &b"abcdefghijklm"[..len]);
                assert_eq!(buf.resident(), capacity);
            }
            let pointer = buf.as_ref().as_ptr();
            Tracker::assert_idle(|| {
                for (result, need, room) in [
                    (buf.try_grow(), 1, 0),
                    (buf.write_slice(b"b"), 1, 0),
                    (buf.try_reserve(usize::MAX), usize::MAX, 13),
                ] {
                    assert!(matches!(result, Err(reserve::Error::Capacity(error)) if {
                        let (required, free) = error.into_parts();
                        (required.get(), free) == (need, room)
                    }));
                }
                buf.write_slice(b"").expect("staging append fits");
                buf.try_reserve(0).expect("staging reservation fits");
                buf.try_reserve(13).expect("staging reservation fits");
            });
            assert_eq!(buf.as_ref().as_ptr(), pointer);
            assert_eq!(buf.as_ref(), b"abcdefghijklm");
            let charge = budget.resident();
            assert_eq!(buf.consume_max(1), 1);
            Tracker::assert_idle(|| {
                buf.try_grow().expect("staging growth fits");
                buf.write_slice(b"z").expect("staging append fits");
            });
            assert_eq!(buf.as_ref(), b"bcdefghijklmz");
            assert_eq!(buf.as_ref().as_ptr(), pointer);
            assert_eq!(budget.resident(), charge);
            buf.clear();
            assert_eq!(buf.resident(), 0);
            assert_eq!(budget.resident(), 3);
        });
    }
}

#[test]
fn growth_retries() {
    for (shared, denied) in [(false, false), (false, true), (true, false), (true, true)] {
        let fixture = Local::try_new().expect("local staging geometry");
        Capacity(fixture.0.resident().get()).scope(|budget| {
            let mut buf = fixture.try_buf(budget).expect("local staging fixture");
            {
                let held = if shared {
                    let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
                    Some(
                        staging::Buf::try_retain(
                            View::new(&buf),
                            budget,
                            slot::Vacant::new(&mut held),
                        )
                        .expect("local backing retention")
                        .into_inner(),
                    )
                } else {
                    None
                };
                let pointer = buf.as_ref().as_ptr();
                let required = if shared { 5 } else { 1 };
                let charge = budget
                    .any()
                    .try_charge(if denied {
                        budget.any().available() - required
                    } else {
                        0
                    })
                    .expect("leave the exact growth budget");
                let ((result, activity), resizes) = Tracker::resizes(|| {
                    Tracker::measure(|| {
                        if denied {
                            buf.write_slice(b"e")
                        } else {
                            Tracker::fail_after(0, || buf.write_slice(b"e"))
                        }
                    })
                });
                result.expect("preferred growth must retry its exact capacity");
                drop(charge);
                assert_eq!((activity[0], activity[2]), (1, usize::from(!shared)));
                assert_eq!(resizes, usize::from(!shared));
                assert_eq!(buf.as_ref(), b"abcde");
                assert_eq!(buf.resident(), 5);
                assert_eq!(budget.resident(), 6 + usize::from(shared) * 4);
                if let Some(held) = held {
                    assert_eq!(held.as_ref(), b"abcd");
                    assert_eq!(held.as_ref().as_ptr(), pointer);
                    assert_ne!(buf.as_ref().as_ptr(), pointer);
                    assert_eq!(buf.consume_max(5), 5);
                    assert_eq!(buf.resident(), 0);
                    assert_eq!(budget.resident(), 5);
                }
            }
            if shared {
                assert_eq!(budget.resident(), 1);
            }
        });
    }
}

#[test]
fn grows_shifted_local() {
    let fixture = Local::try_new().expect("local staging geometry");
    Capacity(fixture.0.resident().get()).scope(|budget| {
        let mut buf = fixture.try_buf(budget).expect("local staging fixture");
        buf.try_consume(1).expect("consumed prefix");
        let pointer = buf.as_ref().as_ptr();
        assert!(matches!(
            Tracker::fail_after(0, || buf.try_reserve(8)),
            Err(reserve::Error::Resident(resident::AllocError::Exhausted(_)))
        ));
        assert_eq!((buf.as_ref().as_ptr(), budget.resident()), (pointer, 5));
        assert_eq!(buf.as_ref(), b"bcd");
        let ((result, allocs), resizes) =
            Tracker::resizes(|| Tracker::counts(|| buf.write_slices([&b"ef"[..], b"ghi"])));
        result.expect("shifted unique growth");
        assert_eq!((allocs, resizes), ([1, 1], 0));
        assert_eq!((buf.resident(), budget.resident()), (8, 9));
        assert_eq!(buf.as_ref(), b"bcdefghi");
        let view = View::new(&buf).try_get(1..4).expect("staged range");
        let mut retained = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        let retained = match staging::Buf::try_share(
            view,
            budget,
            Bound::new(budget.resident()),
            slot::Vacant::new(&mut retained),
        )
        .expect("local account")
        {
            ControlFlow::Continue(retained) => retained.into_inner(),
            ControlFlow::Break(_) => panic!("already charged"),
        };
        assert_eq!(retained.as_ref().as_ptr(), buf.as_ref()[1..].as_ptr());
        drop(buf);
        assert_eq!(retained.as_ref(), b"cde");
        assert_eq!(budget.resident(), 8);
        drop(retained);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn growth_preserves_failure() {
    let fixture = Local::try_new().expect("local staging geometry");
    for shared in [false, true] {
        Capacity(fixture.0.resident().get()).scope(|budget| {
            let mut buf = fixture.try_buf(budget).expect("local staging fixture");
            let held = if shared {
                let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
                Some(
                    staging::Buf::try_retain(View::new(&buf), budget, slot::Vacant::new(&mut held))
                        .expect("local backing retention")
                        .into_inner(),
                )
            } else {
                None
            };
            let pointer = buf.as_ref().as_ptr();
            for denied in [false, true] {
                let _blocker = denied.then(|| {
                    budget
                        .any()
                        .try_charge(budget.any().available() - 2)
                        .expect("leave exactly two resident bytes")
                });
                let before = budget.resident();
                let result =
                    Tracker::assert_idle(|| Tracker::fail_after(0, || buf.write_slice(b"efgh")));

                assert!(match (denied, result) {
                    (true, Err(reserve::Error::Resident(resident::AllocError::Budget(error)))) => {
                        let (need, free) = error.into_parts();
                        (need.get(), free) == (if shared { 8 } else { 4 }, 2)
                    }
                    (false, Err(reserve::Error::Resident(resident::AllocError::Exhausted(_)))) => {
                        true
                    }
                    _ => false,
                });
                assert_eq!(budget.resident(), before);
                assert_eq!(buf.as_ref(), b"abcd");
                assert_eq!(buf.as_ref().as_ptr(), pointer);
                assert_eq!(buf.resident(), 4);
            }
            buf.write_slice(b"efgh").expect("staging append fits");
            assert_eq!(buf.as_ref(), b"abcdefgh");
            if let Some(held) = held {
                assert_eq!(held.as_ref(), b"abcd");
                assert_eq!(held.as_ref().as_ptr(), pointer);
            }
        });
    }
    Capacity(4096).scope(|budget| {
        let planned =
            staging::Plan::new(17, 17).and_then(|plan| staging::Layout::new(1, plan, 1, 0));
        let layout = (planned).expect("valid staging capacity");

        let (failed, activity) = Tracker::activity(|| {
            Tracker::fail_after(0, || staging::Pool::<()>::try_new(budget.any(), layout))
        });
        assert!(matches!(failed, Err(resident::AllocError::Exhausted(_))));
        activity.assert_idle();
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn preserves_vectored_tail() {
    for (account, capacity, expected) in [
        (false, 4, &b"bchi"[..]),
        (false, 8, &b"bcdefghi"[..]),
        (true, 8, &b"bcdefghi"[..]),
    ] {
        Capacity(64).scope(|budget| {
            let plan = staging::Plan::new(4, 8).expect("staging capacity");
            let layout = staging::Layout::new(1, plan, 1, 8).expect("staging layout");
            let pool = if account {
                staging::Pool::try_account(budget.any(), layout)
            } else {
                staging::Pool::try_new(budget.any(), layout)
            }
            .expect("staging pool");
            let mut source = staging::Buf::try_from(&pool).expect("staging owner");
            source.try_reserve(capacity).expect("initial capacity");
            let original = &b"abcdefg"[..capacity - 1];
            source.write_slice(original).expect("initial bytes");
            let mut occupied = staging::Buf::try_from(&pool).expect("spare warm owner");
            occupied
                .write_slice(b"x")
                .expect("occupy warm rotation slot");
            let mut held = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
            let held =
                staging::Buf::try_retain(View::new(&source), budget, slot::Vacant::new(&mut held))
                    .expect("shared backing")
                    .into_inner();
            source.try_consume(1).expect("consumed prefix");
            let pointer = source.as_ref().as_ptr();
            assert!(matches!(
                source.write_slices([&b"h"[..], b"ijklmnop"]),
                Err(reserve::Error::Capacity(_))
            ));
            assert_eq!(source.as_ref(), &original[1..]);
            assert_eq!(held.as_ref(), original);
            {
                let blocker = budget
                    .any()
                    .try_charge(budget.any().available())
                    .expect("resident blocker");
                let result = source.write_slices([&b"h"[..], b"i"]);
                assert!(
                    matches!(
                        result,
                        Err(reserve::Error::Resident(resident::AllocError::Budget(_)))
                            | Err(reserve::Error::Spill {
                                error: resident::AllocError::Budget(_),
                                ..
                            })
                    ),
                    "account={account}, capacity={capacity}, result={result:?}"
                );
                assert_eq!(source.as_ref(), &original[1..]);
                assert_eq!(held.as_ref(), original);
                drop(blocker);
            }
            let result = Tracker::fail_after(0, || source.write_slices([&b"h"[..], b"i"]));
            assert!(matches!(
                result,
                Err(reserve::Error::Resident(resident::AllocError::Exhausted(_)))
                    | Err(reserve::Error::Spill {
                        error: resident::AllocError::Exhausted(_),
                        ..
                    })
            ));
            assert_eq!(source.as_ref(), &original[1..]);
            assert_eq!(source.as_ref().as_ptr(), pointer);
            assert_eq!(held.as_ref(), original);
            source
                .write_slices([&b"h"[..], b"i"])
                .expect("complete retry");
            assert_eq!(source.as_ref(), expected);
            assert_eq!(held.as_ref(), original);
            assert_eq!(occupied.as_ref(), b"x");
        });
    }
}
