pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell, mem::MaybeUninit};

use common::{
    alloc::system::{Activity, Tracker},
    buffer::{Resident, domain::Capacity},
};
use o3::buffer::{
    self, Residency as _, hold,
    resident::{self, staging},
    storage,
    write::{Sink as _, SpareExt as _},
};

#[test]
fn materializes_policy_choices() {
    Capacity(64)
        .try_scope(|budget| {
            let budget = &budget;
            let mut source = (storage::Owned::try_with(8)).expect("the source allocation must fit");
            let mut spare = source.spare();
            spare
                .write_slice(b"payload")
                .expect("the payload must fit the source allocation");
            spare.commit();
            let snap = source.freeze();
            let want = snap.as_slice().as_ptr().wrapping_add(1);

            let sample = Tracker::begin();
            let result = buffer::View::new(&snap).try_get(7..9);
            let error = result.err().expect("range exceeds source");
            assert_eq!((error.start(), error.end(), error.len()), (7, 9, 7));
            let plan = buffer::View::new(&snap)
                .try_get(1..6)
                .expect("the snapshot range must be in bounds");
            assert!(hold::Policy::new(1, 2).choose(plan.len(), &plan));
            let bytes = plan.as_slice();
            let mut shared = MaybeUninit::<resident::Shared<'_>>::uninit();
            let result = hold::raw::Retain::try_retain(plan, budget, &mut shared);
            assert!(sample.finish() == Activity::default());
            result.expect("the bounded view must fit its sharing policy");
            let shared = unsafe { shared.assume_init() };
            assert_eq!(bytes, b"ayloa");
            assert_eq!(shared.as_slice(), bytes);
            assert_eq!(shared.as_slice().as_ptr(), want);
            assert_eq!(shared.resident(), 8);

            let mut copied = MaybeUninit::<resident::Shared<'_>>::uninit();
            let (result, alloc) = Tracker::measure(|| {
                let plan = buffer::View::new(&snap);
                assert!(!hold::Policy::compact().choose(plan.len(), &plan));
                hold::raw::Retain::try_copy(plan, budget, &mut copied)
            });
            assert_eq!(alloc[0], 1);
            assert_eq!(alloc[2], 0);
            result.expect("the compact copy must fit its resident budget");
            let copied = unsafe { copied.assume_init() };
            assert_eq!(copied.as_slice(), b"payload");
            assert_eq!(copied.resident(), 7);
            assert_ne!(copied.as_slice().as_ptr(), snap.as_slice().as_ptr());
        })
        .expect("resident test domain must admit its budget");
}

#[test]
fn policy_bounds() {
    use hold::limits;

    let policy = hold::Policy::new(4 * 1024, 2);

    assert!(
        (policy
            .try_limit(4 * 1024)
            .expect("buffer transition accepted")
            .bytes())
            == (8 * 1024)
    );
    assert!(
        (policy
            .try_limit(4 * 1024 - 1)
            .expect("buffer transition accepted")
            .bytes())
            == (4 * 1024 - 1)
    );
    assert!(
        policy.try_limit(usize::MAX)
            == Err(limits::Error::Scale {
                logical: usize::MAX,
                factor: 2,
            })
    );
    assert!(
        (hold::Policy::new(1, 0)
            .try_limit(7)
            .expect("buffer transition accepted")
            .bytes())
            == (7)
    );
}

#[test]
fn skips_irrelevant_charge() {
    use hold::Policy;

    let policy = Policy::new(4 * 1024, 2);
    let calls = cell::Cell::new(0);
    for (policy, logical, choice) in [
        (policy, 0, false),
        (policy, 4 * 1024 - 1, false),
        (Policy::compact(), usize::MAX, false),
        (Policy::new(1, 0), 7, false),
        (Policy::share(), 1, true),
        (Policy::new(0, 1), usize::MAX, true),
        (Policy::new(0, 2), usize::MAX, true),
    ] {
        assert!(
            policy.choose(
                logical,
                &Resident {
                    bytes: usize::MAX,
                    reads: &calls
                }
            ) == choice
        );
    }
    assert_eq!(calls.get(), 0);
    for (resident, choice) in [(8192, true), (8193, false)] {
        calls.set(0);
        assert!(
            policy.choose(
                4096,
                &Resident {
                    bytes: resident,
                    reads: &calls
                }
            ) == choice
        );
        assert_eq!(calls.get(), 1);
    }
    for (policy, resident, choice, ceiling, reads) in [
        (Policy::compact(), 8, false, 1, 0),
        (Policy::share(), 8, true, 8, 1),
        (Policy::new(1, 2), 8, false, 1, 1),
        (Policy::new(1, 8), 8, true, 8, 1),
        (Policy::share(), 0, true, 1, 1),
    ] {
        calls.set(0);
        let (actual, bound) = policy.choose_with_ceiling(
            std::num::NonZero::<usize>::MIN,
            &Resident {
                bytes: resident,
                reads: &calls,
            },
        );
        assert!(actual == choice);
        assert_eq!((bound, calls.get()), (ceiling, reads));
    }
}

#[test]
fn limit_arithmetic() {
    use hold::limits::{Bound, Error};

    let bound = Bound::new(7);
    assert_eq!(bound.max(9).bytes(), 9);
    assert!(
        (bound
            .try_add(5)
            .expect("buffer transition accepted")
            .bytes())
            == (12)
    );
    assert!(
        (bound
            .try_mul(5)
            .expect("buffer transition accepted")
            .bytes())
            == (35)
    );
    assert!(
        Bound::new(usize::MAX).try_add(1)
            == Err(Error::Add {
                left: Bound::new(usize::MAX),
                right: 1,
            })
    );
    assert!(
        Bound::new(usize::MAX).try_mul(2)
            == Err(Error::Multiply {
                left: Bound::new(usize::MAX),
                right: 2,
            })
    );
}

#[test]
fn cursor_charges_budget() {
    Capacity(8)
        .try_scope(|budget| {
            let mut source = Vec::with_capacity(64);
            source.extend_from_slice(b"abcdefgh");
            let bytes = (storage::Shared::try_from(&mut source))
                .expect("vector sharing must allocate metadata");
            let source = bytes.as_slice().as_ptr().wrapping_add(2);
            let plan = buffer::View::new(&bytes)
                .try_get(2..6)
                .expect("the bytes range must be in bounds");

            let act = {
                let mut shared = MaybeUninit::<resident::Shared<'_>>::uninit();
                let (retained, act) =
                    Tracker::measure(|| hold::raw::Retain::try_copy(plan, &budget, &mut shared));
                retained.expect("selected bytes must fit the resident budget");
                let shared = unsafe { shared.assume_init() };
                assert_eq!(shared.resident(), 4);
                assert_eq!(budget.resident(), 4);
                assert_eq!(shared.as_slice(), b"cdef");
                assert_ne!(shared.as_slice().as_ptr(), source);
                act
            };
            assert_eq!(act[0], 1);
            assert_eq!(act[2], 0);
            assert_eq!(budget.resident(), 0);
        })
        .expect("resident test domain must admit its budget");
}

#[test]
fn returns_inputs() {
    Capacity(0)
        .try_scope(|budget| {
            let budget = &budget;
            let source = (storage::Shared::try_copy(b"one-four"))
                .expect("the rejection source must allocate");
            let input = buffer::View::new(&source);

            let mut copied = MaybeUninit::<storage::Owned<resident::Budget<'_>>>::uninit();
            let error = hold::raw::Retain::try_copy(input, budget, &mut copied)
                .expect_err("zero budget must reject materialization");
            let error = match error {
                hold::Error::Resident(resident::AllocError::Budget(error)) => Some(error),
                _ => None,
            }
            .expect("zero budget must preserve the exact budget failure");
            let (required, free) = error.into_parts();
            assert_eq!(required.get(), 8);
            assert_eq!(free, 0);
            assert_eq!(input.as_slice(), b"one-four");
            assert_eq!(budget.resident(), 0);
        })
        .expect("resident test domain must admit its budget");
}

#[test]
fn retries_staging() {
    for shared in 0..=1 {
        Capacity(32)
            .try_scope(|budget| {
                let budget = &budget;
                let planned = staging::Plan::new(8, 8)
                    .and_then(|plan| staging::Layout::new(2 - shared, plan, shared, 0));
                let layout = (planned).expect("valid staging capacity");

                let pool = (staging::Pool::try_new(budget, layout))
                    .expect("the retry staging pool must allocate");
                let mut window =
                    (staging::Buf::try_from(&pool)).expect("the receive owner must be retained");
                window
                    .write_slice(b"one-four")
                    .expect("the payload must fit the staging window");
                let pointer = window.as_slice().as_ptr().wrapping_add(2);
                let plan;
                let denied = {
                    let blocker = (resident::Exact::try_copy(budget, &[b'r'; 16]))
                        .expect("the remaining sixteen bytes must allocate");
                    plan = buffer::View::new(&window)
                        .try_get(2..6)
                        .expect("the four-byte range must fit");
                    let sample = Tracker::begin();
                    let mut retained = MaybeUninit::<hold::Retained<'_>>::uninit();
                    let denied = hold::raw::Retain::try_retain(plan, budget, &mut retained);
                    assert!(sample.finish() == Activity::default());
                    assert_eq!(blocker.as_slice(), &[b'r'; 16]);
                    assert_eq!(budget.resident(), 32);
                    denied
                };
                let error = denied.expect_err("retention must fail while the budget is occupied");
                let error = match error {
                    hold::Error::Resident(resident::AllocError::Budget(error)) => Some(error),
                    _ => None,
                }
                .expect("retention must preserve the exact budget failure");
                let (need, spare) = error.into_parts();
                assert_eq!(need.get(), if shared == 0 { 4 } else { 8 });
                assert_eq!(spare, 0);
                assert_eq!(budget.resident(), 16);
                {
                    let mut retained = MaybeUninit::<resident::Shared<'_>>::uninit();
                    let (result, ops) = Tracker::measure(|| {
                        hold::raw::Retain::try_retain(plan, budget, &mut retained)
                    });
                    result.expect("retention after budget release");
                    let retained = unsafe { retained.assume_init() };
                    assert_eq!(retained.as_slice(), b"e-fo");
                    assert_eq!(retained.as_slice().as_ptr() == pointer, shared == 1);
                    assert_eq!(ops[0], usize::from(shared == 0));
                    assert_eq!(ops[2], 0);
                    assert_eq!(budget.resident(), 16 + need.get());
                }
                assert_eq!(budget.resident(), 16);
            })
            .expect("resident test domain must admit its budget");
    }
}
