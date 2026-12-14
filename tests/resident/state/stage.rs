use std::num::NonZero;

use crate::common::{
    alloc::system::Tracker,
    buffer::{Destination, Local, domain::Capacity},
};
use o3::base::cell::region;
use o3::buffer::{
    Residency as _, View, hold,
    raw::Policy as _,
    resident::{
        self,
        staging::{self, reserve},
    },
    write::{Sink as _, consume::Consume as _},
};

#[test]
fn accounted_geometry() {
    Capacity(4096).scope(|budget| {
        let plan = staging::Plan::new(17, 17).expect("plan");
        let layout = staging::Layout::new(1, plan, 1, 0).expect("layout");
        let failed = Tracker::assert_idle(|| {
            Tracker::fail_after(0, || staging::Pool::<()>::try_new(budget.any(), layout))
        });
        assert!(matches!(failed, Err(resident::AllocError::Exhausted(_))));
        assert_eq!(budget.resident(), 0);

        let layout = staging::Layout::new(1, plan, 2, 0).expect("layout");
        let bytes = (32 + 3 * 16 + 24 + 2 * 24 + 3 * 17_usize).next_multiple_of(8);
        let (pool, usage) = Tracker::usage(|| staging::Pool::try_new(budget.any(), layout));
        let pool = pool.expect("pool");
        assert_eq!(usage, (2, bytes + 32));
        let mut window = staging::Buf::try_from(&pool).expect("first slot");
        window.write_slice(b"retained").expect("payload");
        assert_eq!(budget.resident(), 51);

        let mut held = Destination::uninit();
        let view = View::new(&window);
        drop(
            held.try_retain(view, budget)
                .expect("first account")
                .into_inner(),
        );
        let retained = Tracker::assert_idle(|| held.try_retain(view, budget))
            .expect("recycled account")
            .into_inner();
        assert_eq!(retained.as_ref().as_ptr(), window.as_ref().as_ptr());
        {
            let mut other = staging::Buf::try_from(&pool).expect("second slot");
            other.write_slice(b"x").expect("second payload");
            let second = Destination::uninit()
                .try_share(View::new(&other), budget, 85)
                .expect("fresh account")
                .expect("admitted")
                .into_inner();
            assert_eq!(second.as_ref().as_ptr(), other.as_ref().as_ptr());
            assert_eq!(budget.resident(), 85);
        }
        assert_eq!(budget.resident(), 68);
        Tracker::assert_idle(|| drop(pool));
        let owner = Tracker::begin();
        drop(window);
        owner.assert_freed(1, 32);
        assert_eq!(retained.as_ref(), b"retained");
        assert_eq!(budget.resident(), 68);
        let last = Tracker::begin();
        drop(retained);
        last.assert_freed(1, bytes);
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
        let mut first = Destination::uninit();
        assert!(
            first
                .try_share(view, retained, 3)
                .expect("fresh cap")
                .is_none()
        );
        {
            let _charge = retained.any().try_charge(5).expect("competing charge");
            assert!(matches!(
                first.try_share(view, retained, 9),
                Err(hold::Error::Resident(resident::AllocError::Budget(error)))
                    if error.into_parts() == (NonZero::<usize>::MIN.saturating_add(3), 3)
            ));
            assert_eq!(retained.resident(), 5);
        }
        let [first, reuse] = [&mut first, &mut Destination::uninit()].map(|out| {
            Tracker::assert_idle(|| out.try_share(view, retained, 4))
                .expect("account")
                .expect("admitted")
                .into_inner()
        });
        assert_eq!(retained.resident(), 4);
        assert_eq!(reuse.as_ref().as_ptr(), source.as_ref().as_ptr());
        let mut unused = Destination::uninit();
        assert!(
            unused
                .try_share(view, retained, 3)
                .expect("occupied cap")
                .is_none()
        );
        let declined =
            Tracker::assert_idle(|| unused.try_share(View::new(source.as_ref()), foreign.any(), 4));
        assert!(declined.expect("foreign account").is_none());
        drop(reuse);
        source.try_consume(2).expect("consumed prefix");
        source.write_slice(b"ef").expect("second backing");
        assert_eq!(first.as_ref(), b"abcd");
        let view = View::new(&source);
        let declined = Tracker::assert_idle(|| unused.try_share(view, retained, 8));
        assert!(declined.expect("full account table").is_none());
        let mut copy = Destination::uninit();
        let (result, allocs) = Tracker::counts(|| copy.try_retain(view, retained));
        let copy = result.expect("mandatory copy fallback").into_inner();
        assert_eq!(allocs, [1, 0]);
        assert_eq!(copy.as_ref(), b"cdef");
        assert_ne!(copy.as_ref().as_ptr(), source.as_ref().as_ptr());
        assert_eq!(retained.resident(), 8);
        drop(copy);
        drop(first);
        assert_eq!(retained.resident(), 0);
        let mut last = Destination::uninit();
        let last = Tracker::assert_idle(|| last.try_share(view, retained, 4))
            .expect("released account")
            .expect("readmitted")
            .into_inner();
        assert_eq!(last.as_ref().as_ptr(), source.as_ref().as_ptr());
        drop(last);
        assert_eq!(retained.resident(), 0);
    });
}

#[test]
fn preserves_numeric_bounds() {
    let max = u32::MAX as usize;
    for (warm, limit) in [(1, 1), (1, max), (max - 1, max), (max, max)] {
        let plan = Tracker::assert_idle(|| staging::Plan::new(warm, limit))
            .expect("valid staging capacity");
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
    for (input, consumed, append) in [
        (b"abcd".as_slice(), 0, false),
        (b"abcdefg", 2, false),
        (b"abcdefg", 2, true),
    ] {
        let mut domains = [const { resident::Domain::new() }; 3];
        region::Seed::scope(&mut domains, |seed, [storage, retained, copied]| {
            let (seed, store) = seed.split();
            let (seed, copy) = seed.split();
            let budget = storage
                .try_budget(layout.resident().get(), store)
                .expect("storage budget")
                .any();
            let retained = retained.try_budget(16, seed).expect("retained budget");
            let pool = staging::Pool::try_account(budget, layout).expect("staging pool");
            let mut source = staging::Buf::try_from(&pool).expect("staging owner");
            source.try_reserve(12).expect("initial backing");
            source.write_slice(input).expect("initialized prefix");
            if consumed != 0 {
                source.try_consume(consumed).expect("consumed prefix");
            }
            let pointer = source.as_ref().as_ptr();
            let view = View::new(&source);
            let held = Destination::uninit()
                .try_retain(view, retained)
                .expect("retained input")
                .into_inner();
            if consumed == 0 {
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
                return;
            }
            if !append {
                let copied = copied.try_budget(5, copy).expect("copy budget");
                let copy = Destination::uninit()
                    .try_retain(View::new(source.as_ref()), copied.any())
                    .expect("foreign budget copy")
                    .into_inner();
                assert_eq!(copy.as_ref(), b"cdefg");
                assert_ne!(copy.as_ref().as_ptr(), pointer);
                assert_eq!(copied.resident(), 5);
                drop(copy);
                assert_eq!(copied.resident(), 0);
            }
            let grow = |source: &mut staging::Buf<'_, ()>| {
                if append {
                    source.write_slices([&b"ABCDE"[..], &[], &b"FGHIJK"[..]])
                } else {
                    source.try_reserve(16)
                }
            };
            let failed = grow(&mut source);
            assert!(matches!(
                (append, failed),
                (
                    false,
                    Err(reserve::Error::Resident(resident::AllocError::Budget(_)))
                ) | (
                    true,
                    Err(reserve::Error::Spill {
                        error: resident::AllocError::Budget(_),
                        ..
                    })
                )
            ));
            assert_eq!(held.as_ref(), b"cdefg");
            assert_eq!(retained.resident(), 12);
            drop(held);
            let failed = Tracker::fail_after(0, || grow(&mut source));
            assert!(matches!(
                (append, failed),
                (
                    false,
                    Err(reserve::Error::Resident(resident::AllocError::Exhausted(_)))
                ) | (
                    true,
                    Err(reserve::Error::Spill {
                        error: resident::AllocError::Exhausted(_),
                        ..
                    })
                )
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
            let held = Destination::uninit()
                .try_retain(View::new(&source), retained)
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
fn empty_budget_error() {
    let plan = staging::Plan::new(4, 16).expect("staging capacity");
    let fixture = Local(staging::Layout::new(1, plan, 1, 0).expect("staging layout"));
    for charged in [false, true] {
        Capacity(fixture.0.resident().get()).scope(|budget| {
            let budget = budget.any();
            let pool = fixture.try_pool(budget, charged).expect("pool");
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
    let plan = staging::Plan::new(3, 13).expect("plan");
    let fixture = Local(staging::Layout::new(1, plan, 0, 13).expect("layout"));
    for shared in [false, true] {
        Capacity(fixture.0.resident().get()).scope(|budget| {
            let budget = budget.any();
            let pool = fixture.try_pool(budget, shared).expect("pool");
            let mut buf = staging::Buf::try_from(&pool).expect("buffer");
            let rejected = Tracker::assert_idle(|| {
                buf.try_reserve(0).expect("empty reservation");
                buf.write_slice(b"").expect("empty append");
                buf.try_reserve(14)
            });
            assert!(matches!(rejected, Err(reserve::Error::Capacity(error))
                    if error.into_parts() == (NonZero::<usize>::MIN.saturating_add(13), 13)));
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
            for grow in [false, true] {
                for (len, capacity) in [(1, 3), (3, 3), (4, 6), (6, 6), (9, 12), (12, 12), (13, 13)]
                {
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
            }
        });
    }
}

#[test]
fn growth_retries() {
    let fixture = Local::try_new().expect("local staging geometry");
    for shared in [false, true] {
        for (append, limited) in [(b"e".as_slice(), false), (b"e", true), (b"efgh", false)] {
            Capacity(fixture.0.resident().get()).scope(|budget| {
                let mut buf = fixture.try_buf(budget).expect("local staging fixture");
                let held = shared.then(|| {
                    Destination::uninit()
                        .try_retain(View::new(&buf), budget)
                        .expect("local backing retention")
                        .into_inner()
                });
                let pointer = buf.as_ref().as_ptr();
                let budget = budget.any();
                if append.len() == 4 {
                    for denied in [false, true] {
                        let _blocker = denied.then(|| {
                            budget
                                .try_charge(budget.available() - 2)
                                .expect("leave two bytes")
                        });
                        let before = budget.resident();
                        let result = Tracker::assert_idle(|| {
                            Tracker::fail_after(0, || buf.write_slice(append))
                        });
                        assert!(match (denied, result) {
                            (
                                true,
                                Err(reserve::Error::Resident(resident::AllocError::Budget(error))),
                            ) => {
                                let (need, free) = error.into_parts();
                                (need.get(), free) == (if shared { 8 } else { 4 }, 2)
                            }
                            (
                                false,
                                Err(reserve::Error::Resident(resident::AllocError::Exhausted(_))),
                            ) => true,
                            _ => false,
                        });
                        assert_eq!(budget.resident(), before);
                        assert_eq!(buf.as_ref(), b"abcd");
                        assert_eq!(buf.as_ref().as_ptr(), pointer);
                        assert_eq!(buf.resident(), 4);
                    }
                    buf.write_slice(append).expect("retry");
                    assert_eq!(buf.as_ref(), b"abcdefgh");
                } else {
                    let required = if shared { 5 } else { 1 };
                    let charge = budget
                        .try_charge(if limited {
                            budget.available() - required
                        } else {
                            0
                        })
                        .expect("leave the exact growth budget");
                    let ((result, counts), resizes) = Tracker::resizes(|| {
                        Tracker::counts(|| {
                            if limited {
                                buf.write_slice(append)
                            } else {
                                Tracker::fail_after(0, || buf.write_slice(append))
                            }
                        })
                    });
                    result.expect("exact retry");
                    drop(charge);
                    assert_eq!(counts, [1, usize::from(!shared)]);
                    assert_eq!(resizes, usize::from(!shared));
                    assert_eq!(buf.as_ref(), b"abcde");
                    assert_eq!(buf.resident(), 5);
                    assert_eq!(budget.resident(), 6 + usize::from(shared) * 4);
                }
                if let Some(held) = held {
                    assert_eq!(held.as_ref(), b"abcd");
                    assert_eq!(held.as_ref().as_ptr(), pointer);
                    if append.len() == 1 {
                        assert_ne!(buf.as_ref().as_ptr(), pointer);
                        assert_eq!(buf.consume_max(5), 5);
                        assert_eq!(buf.resident(), 0);
                        assert_eq!(budget.resident(), 5);
                        drop(held);
                        assert_eq!(budget.resident(), 1);
                    }
                }
            });
        }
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
        let retained = Destination::uninit()
            .try_share(view, budget, budget.resident())
            .expect("local account")
            .expect("already charged")
            .into_inner();
        assert_eq!(retained.as_ref().as_ptr(), buf.as_ref()[1..].as_ptr());
        drop(buf);
        assert_eq!(retained.as_ref(), b"cde");
        assert_eq!(budget.resident(), 8);
        drop(retained);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn preserves_vectored_tail() {
    let plan = staging::Plan::new(4, 8).expect("staging capacity");
    let fixture = Local(staging::Layout::new(1, plan, 1, 8).expect("staging layout"));
    for (account, capacity, expected) in [
        (false, 4, &b"bchi"[..]),
        (false, 8, &b"bcdefghi"[..]),
        (true, 8, &b"bcdefghi"[..]),
    ] {
        Capacity(64).scope(|budget| {
            let pool = fixture.try_pool(budget.any(), account).expect("pool");
            let mut source = staging::Buf::try_from(&pool).expect("staging owner");
            source.try_reserve(capacity).expect("initial capacity");
            let original = &b"abcdefg"[..capacity - 1];
            source.write_slice(original).expect("initial bytes");
            let mut occupied = staging::Buf::try_from(&pool).expect("spare warm owner");
            occupied
                .write_slice(b"x")
                .expect("occupy warm rotation slot");
            let held = Destination::uninit()
                .try_retain(View::new(&source), budget)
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
            let tail = [b"h".as_slice(), b"i"];
            for denied in [true, false] {
                let _blocker = denied.then(|| {
                    budget
                        .any()
                        .try_charge(budget.any().available())
                        .expect("resident blocker")
                });
                let result = if denied {
                    source.write_slices(tail)
                } else {
                    Tracker::fail_after(0, || source.write_slices(tail))
                };
                let error = match result {
                    Err(reserve::Error::Resident(error)) if capacity == 8 && !account => error,
                    Err(reserve::Error::Spill { error, .. }) if capacity == 4 || account => error,
                    _ => panic!("account={account}, capacity={capacity}, result={result:?}"),
                };
                assert!(matches!(
                    (denied, error),
                    (true, resident::AllocError::Budget(_))
                        | (false, resident::AllocError::Exhausted(_))
                ));
                assert_eq!(source.as_ref(), &original[1..]);
                assert_eq!(source.as_ref().as_ptr(), pointer);
                assert_eq!(held.as_ref(), original);
            }
            source.write_slices(tail).expect("complete retry");
            assert_eq!(source.as_ref(), expected);
            assert_eq!(held.as_ref(), original);
            assert_eq!(occupied.as_ref(), b"x");
        });
    }
}
