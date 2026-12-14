mod growth;
mod owners;
mod stage;

use std::{mem, num};

use crate::common::{
    alloc::system::Tracker,
    buffer::{Destination, domain::Capacity},
};
use o3::{
    base::cell::region,
    buffer::{
        View,
        pool::{self, state},
        raw::Policy as _,
        resident::{self, staging},
        storage::{self, alloc::Error::Budget},
        write::{Commit, Sink as _, SpareExt as _},
    },
};

#[test]
fn slices_use_one_alloc() {
    Capacity(0).scope(|budget| {
        let empty = Tracker::assert_idle(|| resident::Exact::try_slices(budget.any(), [&[], &[]]))
            .expect("empty slices");
        assert!(empty.as_ref().is_empty());
        assert_eq!(budget.resident(), 0);
    });
    Capacity(6).scope(|budget| {
        let budget = budget.any();
        let (exact, allocs) =
            Tracker::measure(|| resident::Exact::try_slices(budget, [&b"pre"[..], &[], b"tag"]));
        let exact = exact.expect("six-byte resident owner");
        assert_eq!((allocs[0], allocs[2]), (1, 0));
        assert_eq!(exact.as_ref(), b"pretag");
        let exact = {
            let clone = exact.try_clone().expect("second exact edge");
            drop(exact);
            clone
        };
        let clone = {
            let shared = exact.into_shared();
            shared.try_clone().expect("second edge")
        };
        assert_eq!(budget.resident(), 6);
        let ((), freed) = Tracker::measure(move || assert_eq!(clone.as_ref(), b"pretag"));
        assert_eq!(freed, [0, 0, 1, allocs[1]]);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn transfers_unique() {
    let (owner, built) = Tracker::measure(|| {
        Capacity(8)
            .try_scope(|budget| {
                let mut owner =
                    storage::Owned::try_allocate(budget.any(), 8).expect("resident owner");
                let mut spare = owner.spare();
                spare.write_slice(b"body").expect("initialized prefix");
                Commit::commit(spare);
                let owner = storage::Shared::<resident::State<'_>>::from(owner)
                    .project(1..3)
                    .expect("projected extent");
                let pointer = owner.as_ref().as_ptr();
                let sibling = owner.try_clone().expect("shared edge");
                let owner = Tracker::assert_idle(|| owner.try_owned())
                    .err()
                    .expect("shared resident stays bound");
                assert_eq!(budget.resident(), 8);
                assert_eq!(owner.as_ref().as_ptr(), pointer);
                drop(sibling);
                let owner =
                    Tracker::assert_idle(|| owner.try_owned()).expect("sole resident transfers");
                assert_eq!(budget.resident(), 0);
                assert_eq!(owner.as_ref().as_ptr(), pointer);
                assert_eq!(owner.as_ref(), b"od");
                owner
            })
            .expect("resident domain")
    });
    assert_eq!((built[0], built[2]), (1, 0));
    let sibling = owner.try_clone().expect("independent shared edge");
    drop(owner);
    assert_eq!(sibling.as_ref(), b"od");
    let ((), freed) = Tracker::measure(|| drop(sibling));
    assert_eq!(freed, [0, 0, 1, built[1]]);
}

#[test]
fn retains_independent_view() {
    let pool = pool::Pool::<state::Uninit>::try_new(1, 16).expect("pool");
    for (start, expected) in [(0, b"borrowed".as_slice()), (1, b"orr")] {
        let mut span = pool.borrow().expect("slot");
        let mut spare = span.spare();
        assert_eq!(spare.write(b"borrowed"), 8);
        Commit::commit(spare);
        let pointer = span.as_ref().as_ptr().wrapping_add(start);
        let source = storage::Shared::<resident::State<'_>>::from(span.freeze());
        let retained = if start == 0 {
            Tracker::assert_idle(|| source.try_detach()).expect("plain slot")
        } else {
            let view = View::new(&source).get(1..4).expect("range");
            assert_eq!(view.as_slice().as_ptr(), pointer);
            let owner = Tracker::assert_idle(|| view.try_own()).expect("retain");
            drop(source);
            owner.expect("independent")
        };
        assert_eq!(retained.as_ref().as_ptr(), pointer);
        assert_eq!(retained.as_ref(), expected);
        assert_eq!(pool.available(), 0);
        drop(retained);
        assert_eq!(pool.available(), 1);
    }

    let bytes = [1, 2];
    let scoped = storage::Shared::<resident::State<'_>>::from(bytes.as_slice());
    let view = View::new(&scoped);
    let part = view.get(0..1).expect("range");
    assert!(part.try_own().expect("scope").is_none());
    let empty = view.get(0..0).expect("empty");
    assert!(
        empty
            .try_own()
            .expect("retain")
            .expect("independent")
            .is_empty()
    );
}

#[test]
fn rejects_resident_pool() {
    Capacity(24).scope(|budget| {
        let plan = staging::Plan::new(8, 8).expect("plan");
        let layout = staging::Layout::new(1, plan, 1, 0).expect("layout");
        let pool = staging::Pool::try_new(budget.any(), layout).expect("pool");
        let mut window = staging::Buf::try_from(&pool).expect("owner");
        window.write_slice(b"resident").expect("payload");
        let pointer = window.as_ref().as_ptr();
        let shared = Destination::uninit()
            .try_retain(View::new(&window), budget)
            .expect("the received bytes must retain their accounted owner")
            .into_inner();

        let shared = Tracker::assert_idle(|| shared.try_detach())
            .err()
            .expect("resident owner stays bound");
        let (result, count) = Tracker::count(|| storage::Shared::try_copy(shared.as_ref()));
        let escaped = result.expect("resident bytes must copy into plain storage");

        assert_eq!(count, 1);
        assert_ne!(escaped.as_ref().as_ptr(), pointer);
        assert_eq!(escaped.as_ref(), b"resident");
    });
}

#[test]
fn rejects_reuse() {
    let mut domain = resident::Domain::new();
    region::Seed::scope(&mut domain, |seed, domain| {
        let budget = domain
            .try_budget(8, seed)
            .expect("a fresh domain must admit its first generation")
            .any();
        let charge = (budget.try_charge(8)).expect("the exact budget must be available");
        mem::forget(charge);
    });
    for capacity in [0, 4, 16] {
        region::Seed::scope(&mut domain, |seed, domain| {
            assert_eq!(
                domain.try_budget(capacity, seed).err(),
                Some(resident::Reuse {
                    retained: num::NonZero::<usize>::MIN.saturating_add(7),
                    previous: 8,
                    requested: capacity,
                })
            );
        });
    }
}

#[test]
fn rejects_growth() {
    let mut domain = resident::Domain::new();
    region::Seed::scope(&mut domain, |seed, domain| {
        let budget = domain
            .try_budget(10, seed)
            .expect("a fresh domain must admit its first generation")
            .any();
        {
            let mut first = (budget.try_charge(7)).expect("seven bytes must fit");
            {
                let second = (budget.try_charge(3)).expect("the remaining three bytes must fit");
                assert_eq!(second.capacity(), 3);
                assert!(matches!(first.try_resize(8), Err(error) if
                    error.into_parts() == (num::NonZero::<usize>::MIN, 0)));
                assert_eq!((first.capacity(), budget.resident()), (7, 10));
            }
            assert_eq!(first.try_resize(9), Ok(()));
            assert_eq!((first.capacity(), budget.available()), (9, 1));
        }
        assert_eq!(budget.resident(), 0);
    });
    region::Seed::scope(&mut domain, |seed, domain| {
        let budget = domain
            .try_budget(0, seed)
            .expect("released credit must permit a new empty generation")
            .any();
        assert_eq!((budget.capacity(), budget.resident()), (0, 0));
    });
}

#[test]
fn admits_full_width() {
    Capacity(usize::MAX).scope(|budget| {
        let budget = budget.any();
        assert_eq!(budget.resident(), 0);
        {
            let mut charge = (budget.try_charge(usize::MAX))
                .expect("the full limit must be chargeable without overflow");
            assert_eq!(budget.available(), 0);
            let empty = (budget.try_charge(0)).expect("a zero charge must require no capacity");
            assert_eq!(empty.capacity(), 0);
            let result = budget.try_charge(1);
            let error = result
                .err()
                .expect("a full budget must reject an additional byte");
            assert_eq!(error.into_parts(), (num::NonZero::<usize>::MIN, 0));
            assert_eq!(charge.try_resize(1), Ok(()));
            assert_eq!(budget.available(), usize::MAX - 1);
        }
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn tracks_resident_owner() {
    Capacity(4).scope(|budget| {
        let budget = budget.any();
        let mut bytes = storage::Owned::try_allocate(budget, 4).expect("resident owner");
        let ptr = bytes.as_ref().as_ptr();
        let mut spare = bytes.spare();
        spare.write_slice(b"data").expect("payload");
        Commit::commit(spare);
        {
            let clone = {
                let shared = storage::Shared::<resident::State<'_>>::from(bytes);
                let clone = shared.try_clone().expect("asserted retained edge");
                assert_eq!(shared.as_ref().as_ptr(), ptr);
                assert_eq!(clone.as_ref().as_ptr(), ptr);
                assert_eq!(budget.resident(), 4);
                assert!(matches!(
                    storage::Owned::try_allocate(budget, 1),
                    Err(storage::AllocError::Alloc(Budget(error)))
                        if error.into_parts() == (num::NonZero::<usize>::MIN, 0)
                ));
                clone
            };
            assert_eq!(clone.as_ref().as_ptr(), ptr);
            assert_eq!(budget.resident(), 4);
        }
        assert_eq!(budget.resident(), 0);
    });
}
