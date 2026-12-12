pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell, mem::MaybeUninit, num::NonZero};

use common::{
    alloc::system::Tracker,
    buffer::{Resident, domain::Capacity},
};
use o3::{
    buffer::{
        self, Residency as _, hold,
        resident::{self, staging},
        storage,
        write::{Commit, Sink as _, SpareExt as _},
    },
    mem::slot,
};

#[test]
fn policy_choices() {
    Capacity(64).scope(|budget| {
        let budget = budget.any();
        let mut source = (storage::Owned::try_with(8)).expect("the source allocation must fit");
        let mut spare = source.spare();
        spare
            .write_slice(b"payload")
            .expect("the payload must fit the source allocation");
        Commit::commit(spare);
        let snap = source.freeze();
        let want = snap.as_ref().as_ptr().wrapping_add(1);

        let sample = Tracker::begin();
        let plan = buffer::View::new(&snap)
            .try_get(1..6)
            .expect("the snapshot range must be in bounds");
        assert!(
            NonZero::new(plan.len())
                .is_some_and(|logical| hold::Policy::new(1, 2).can_share(logical, &plan))
        );
        let bytes = plan.as_slice();
        let mut shared = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        let result = hold::raw::Retain::try_retain(plan, budget, slot::Vacant::new(&mut shared));
        sample.finish().assert_idle();
        let shared = result
            .expect("the bounded view must fit its sharing policy")
            .into_inner();
        assert_eq!(bytes, b"ayloa");
        assert_eq!(shared.as_ref(), bytes);
        assert_eq!(shared.as_ref().as_ptr(), want);
        assert_eq!(shared.resident(), 8);

        let mut copied = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
        let (result, alloc) = Tracker::measure(|| {
            let plan = buffer::View::new(&snap);
            let logical = NonZero::new(plan.len()).expect("the snapshot is not empty");
            assert!(!hold::Policy::new(usize::MAX, 0).can_share(logical, &plan));
            hold::raw::Retain::try_copy(plan, budget, slot::Vacant::new(&mut copied))
        });
        assert_eq!(alloc[0], 1);
        assert_eq!(alloc[2], 0);
        let copied = result
            .expect("the compact copy must fit its resident budget")
            .into_inner();
        assert_eq!(copied.as_ref(), b"payload");
        assert_eq!(copied.resident(), 7);
        assert_ne!(copied.as_ref().as_ptr(), snap.as_ref().as_ptr());
    });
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
        (Policy::new(usize::MAX, 0), usize::MAX, false),
        (Policy::new(1, 0), 7, false),
        (Policy::new(0, usize::MAX), 1, true),
        (Policy::new(0, 1), usize::MAX, true),
        (Policy::new(0, 2), usize::MAX, true),
    ] {
        let source = Resident {
            bytes: usize::MAX,
            reads: &calls,
        };
        assert!(
            NonZero::new(logical).is_some_and(|logical| policy.can_share(logical, &source))
                == choice
        );
    }
    assert_eq!(calls.get(), 0);
    for (resident, choice) in [(8192, true), (8193, false)] {
        calls.set(0);
        assert!(
            policy.can_share(
                NonZero::<usize>::MIN.saturating_add(4095),
                &Resident {
                    bytes: resident,
                    reads: &calls
                }
            ) == choice
        );
        assert_eq!(calls.get(), 1);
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
    Capacity(8).scope(|budget| {
        let budget = budget.any();
        let mut source = Vec::with_capacity(64);
        source.extend_from_slice(b"abcdefgh");
        let bytes = (storage::Shared::try_from(&mut source))
            .expect("vector sharing must allocate metadata");
        let source = bytes.as_ref().as_ptr().wrapping_add(2);
        let plan = buffer::View::new(&bytes)
            .try_get(2..6)
            .expect("the bytes range must be in bounds");

        let act = {
            let mut shared = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
            let (retained, act) = Tracker::measure(|| {
                hold::raw::Retain::try_copy(plan, budget,slot::Vacant::new(&mut shared))
            });
            let shared = retained
                .expect("selected bytes must fit the resident budget")
                .into_inner();
            assert_eq!(shared.resident(), 4);
            assert_eq!(budget.resident(), 4);
            assert_eq!(shared.as_ref(), b"cdef");
            assert_ne!(shared.as_ref().as_ptr(), source);
            act
        };
        assert_eq!(act[0], 1);
        assert_eq!(act[2], 0);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn returns_inputs() {
    Capacity(0).scope(|budget| {
        let budget = budget.any();
        let source =
            (storage::Shared::try_copy(b"one-four")).expect("the rejection source must allocate");
        let input = buffer::View::new(&source);

        let mut copied = MaybeUninit::<storage::Owned<resident::Budget<'_>>>::uninit();
        assert!(matches!(
            hold::raw::Retain::try_copy(input, budget, slot::Vacant::new(&mut copied)),
            Err(hold::Error::Resident(resident::AllocError::Budget(error))) if {
                let (need, free) = error.into_parts();
                (need.get(), free) == (8, 0)
            }
        ));
        assert_eq!(input.as_slice(), b"one-four");
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn retries_staging() {
    for shared in 0..=1 {
        Capacity(32).scope(|budget| {
            let planned = staging::Plan::new(8, 8)
                .and_then(|plan| staging::Layout::new(2 - shared, plan, shared, 0));
            let layout = (planned).expect("valid staging capacity");

            let pool = (staging::Pool::try_new(budget.any(), layout))
                .expect("the retry staging pool must allocate");
            let mut window =
                (staging::Buf::try_from(&pool)).expect("the receive owner must be retained");
            window
                .write_slice(b"one-four")
                .expect("the payload must fit the staging window");
            let pointer = window.as_ref().as_ptr().wrapping_add(2);
            let plan;
            let denied = {
                let blocker = (resident::Exact::try_copy(budget.any(), &[b'r'; 16]))
                    .expect("the remaining sixteen bytes must allocate");
                plan = buffer::View::new(&window)
                    .try_get(2..6)
                    .expect("the four-byte range must fit");
                let sample = Tracker::begin();
                let mut retained = MaybeUninit::<storage::Shared<hold::Owner<'_>>>::uninit();
                let denied =
                    hold::raw::Retain::try_retain(plan, budget, slot::Vacant::new(&mut retained));
                sample.finish().assert_idle();
                assert_eq!(blocker.as_ref(), &[b'r'; 16]);
                assert_eq!(budget.resident(), 32);
                denied.map(drop)
            };
            let need = if shared == 0 { 4 } else { 8 };
            assert!(matches!(denied,
                Err(hold::Error::Resident(resident::AllocError::Budget(error))) if {
                    let (count, spare) = error.into_parts();
                    (count.get(), spare) == (need, 0)
                }
            ));
            assert_eq!(budget.resident(), 16);
            {
                let mut retained = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
                let (result, ops) = Tracker::measure(|| {
                    hold::raw::Retain::try_retain(plan, budget, slot::Vacant::new(&mut retained))
                });
                let retained = result.expect("retention after budget release").into_inner();
                assert_eq!(retained.as_ref(), b"e-fo");
                assert_eq!(retained.as_ref().as_ptr() == pointer, shared == 1);
                assert_eq!(ops[0], usize::from(shared == 0));
                assert_eq!(ops[2], 0);
                assert_eq!(budget.resident(), 16 + need);
            }
            assert_eq!(budget.resident(), 16);
        });
    }
}
