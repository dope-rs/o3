pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, mem::MaybeUninit, num::NonZero};

use common::{
    alloc::system::Tracker,
    buffer::{Resident, domain::Capacity},
};
use o3::{
    buffer::{
        Residency as _, View,
        hold::{
            self, Policy,
            limits::{Bound, Error},
            raw::Retain,
        },
        resident::{self, staging},
        storage::{NonEmpty, Owned, Shared},
        write::Sink as _,
    },
    mem::slot::Vacant,
};

#[test]
fn policy_choices() {
    let mut source = Owned::try_with(8).expect("source");
    source.write_slice(b"payload").expect("payload");
    let snap = source.freeze();
    let mut vec = Vec::with_capacity(64);
    vec.extend_from_slice(b"abcdefgh");
    let bytes = Shared::try_from(&mut vec).expect("vector sharing");
    let middle = View::new(&bytes).try_get(2..6).expect("middle");

    for (cap, input, want, probe) in [
        (64, View::new(&snap), b"payload".as_slice(), Some(1..6)),
        (8, middle, b"cdef", None),
    ] {
        Capacity(cap).scope(|budget| {
            let budget = budget.any();
            let mut place = MaybeUninit::<Shared<resident::State<'_>>>::uninit();
            let (shared, capped);
            if let Some(range) = probe {
                let sample = Tracker::begin();
                let view = input.try_get(range).expect("interior");
                let part = NonEmpty::try_new(view).expect("selection");
                let len = part.len();
                assert!(Policy::new(1, 2).can_share(len, &view));
                shared = budget.try_retain(part).expect("retain");
                assert!(!Policy::new(1, 1).can_share(len, &view));
                let slot = Retain::try_share(view, budget, Bound::new(7), Vacant::new(&mut place))
                    .expect("probe")
                    .break_value()
                    .expect("over cap");
                capped = Retain::try_share(view, budget, Bound::new(8), slot)
                    .expect("probe")
                    .continue_value()
                    .expect("at cap")
                    .into_inner();
                assert_eq!(view.as_slice(), b"ayloa");
                assert_eq!(shared.resident(), 8);
                for held in [shared.as_ref(), capped.as_ref()] {
                    assert_eq!(held, view.as_slice());
                    assert_eq!(held.as_ptr(), snap.as_ref()[1..].as_ptr());
                }
                let full = NonZero::new(input.len()).expect("full payload");
                assert!(!Policy::new(usize::MAX, 0).can_share(full, &input));
                sample.finish().assert_idle();
            }
            let (result, counts) =
                Tracker::counts(|| Retain::try_copy(input, budget, Vacant::new(&mut place)));
            let copy = result.expect("compact copy").into_inner();
            assert_eq!(counts, [1, 0]);
            assert_eq!(copy.as_ref(), want);
            assert_ne!(copy.as_ref().as_ptr(), input.as_slice().as_ptr());
            assert_eq!(copy.resident(), want.len());
            assert_eq!(budget.resident(), want.len());
            drop(copy);
            assert_eq!(budget.resident(), 0);
        });
    }
}

#[test]
fn copy_slice() {
    Capacity(2).scope(|budget| {
        let budget = budget.any();
        let mut bytes = *b"body";
        let view = View::new(bytes.as_slice()).try_get(1..3).expect("interior");
        let mut place = MaybeUninit::<Shared<hold::Owner<'_>>>::uninit();
        let sample = Tracker::begin();
        let vacant = Retain::try_share(view, budget, Bound::new(2), Vacant::new(&mut place))
            .expect("share probe")
            .break_value()
            .expect("borrowed slice must decline");
        sample.finish().assert_idle();
        let copied = Retain::try_retain(view, budget, vacant)
            .expect("selected bytes fit")
            .into_inner();
        bytes.fill(0);
        assert_eq!(copied.as_ref(), b"od");
        assert_eq!(budget.resident(), 2);
        drop(copied);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn policy_bounds() {
    let policy = Policy::new(4096, 2);
    let bound = Bound::new(7);
    let logical = usize::MAX;
    let left = Bound::new(logical);
    assert_eq!(bound.max(9).bytes(), 9);
    for (result, want) in [
        (policy.try_limit(4096), Ok(8192)),
        (policy.try_limit(4095), Ok(4095)),
        (Policy::new(1, 0).try_limit(7), Ok(7)),
        (bound.try_add(5), Ok(12)),
        (bound.try_mul(5), Ok(35)),
        (
            policy.try_limit(logical),
            Err(Error::Scale { logical, factor: 2 }),
        ),
        (left.try_add(1), Err(Error::Add { left, right: 1 })),
        (left.try_mul(2), Err(Error::Multiply { left, right: 2 })),
    ] {
        assert_eq!(result, want.map(Bound::new));
    }
}

#[test]
fn skips_irrelevant_charge() {
    let policy = Policy::new(4096, 2);
    let max = usize::MAX;
    for (policy, logical, bytes, choice, reads) in [
        (policy, 0, max, false, 0),
        (policy, 4095, max, false, 0),
        (Policy::new(max, 0), max, max, false, 0),
        (Policy::new(1, 0), 7, max, false, 0),
        (Policy::new(0, max), 1, max, true, 0),
        (Policy::new(0, 1), max, max, true, 0),
        (Policy::new(0, 2), max, max, true, 0),
        (policy, 4096, 8192, true, 1),
        (policy, 4096, 8193, false, 1),
    ] {
        let calls = Cell::new(0);
        let source = Resident {
            bytes,
            reads: &calls,
        };
        let shared = NonZero::new(logical).is_some_and(|len| policy.can_share(len, &source));
        assert_eq!((shared, calls.get()), (choice, reads));
    }
}

#[test]
fn returns_inputs() {
    Capacity(0).scope(|budget| {
        let source = Shared::try_copy(b"one-four").expect("rejection source");
        let input = View::new(&source);
        let mut place = MaybeUninit::<Owned<resident::Budget<'_>>>::uninit();
        let result = Retain::try_copy(input, budget.any(), Vacant::new(&mut place));
        assert!(matches!(result,
            Err(hold::Error::Resident(resident::AllocError::Budget(e)))
                if (e.requested.get(), e.available) == (8, 0)
        ));
        assert_eq!(input.as_slice(), b"one-four");
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn retries_staging() {
    for (shared, need, allocs) in [(0, 4, 1), (1, 8, 0)] {
        Capacity(32).scope(|budget| {
            let plan = staging::Plan::new(8, 8).expect("plan");
            let layout = staging::Layout::new(2 - shared, plan, shared, 0).expect("layout");
            let pool = staging::Pool::try_new(budget.any(), layout).expect("staging pool");
            let mut window = staging::Buf::try_from(&pool).expect("receive owner");
            window.write_slice(b"one-four").expect("payload");
            let pointer = window.as_ref().as_ptr().wrapping_add(2);
            let blocker = resident::Exact::try_slices(budget.any(), [&[b'r'; 16]]).expect("block");
            let view = View::new(&window).try_get(2..6).expect("middle");
            let mut place = MaybeUninit::<Shared<hold::Owner<'_>>>::uninit();
            let denied =
                Tracker::assert_idle(|| Retain::try_retain(view, budget, Vacant::new(&mut place)));
            assert!(matches!(denied,
                Err(hold::Error::Resident(resident::AllocError::Budget(e)))
                    if (e.requested.get(), e.available) == (need, 0)
            ));
            assert_eq!(blocker.as_ref(), &[b'r'; 16]);
            assert_eq!(budget.resident(), 32);
            drop(blocker);
            assert_eq!(budget.resident(), 16);
            let mut place = MaybeUninit::<Shared<resident::State<'_>>>::uninit();
            let (result, counts) =
                Tracker::counts(|| Retain::try_retain(view, budget, Vacant::new(&mut place)));
            let held = result.expect("retry after release").into_inner();
            assert_eq!(held.as_ref(), b"e-fo");
            assert_eq!(held.as_ref().as_ptr() == pointer, shared == 1);
            assert_eq!(counts, [allocs, 0]);
            assert_eq!(budget.resident(), 16 + need);
            drop(held);
            assert_eq!(budget.resident(), 16);
        });
    }
}
