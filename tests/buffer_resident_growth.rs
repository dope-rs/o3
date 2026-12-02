pub mod common;

use std::pin::Pin;

use common::{alloc::system::Tracker, buffer::domain::Capacity};
use o3::{
    alloc,
    base::cell::region,
    buffer::{raw::Policy as _, resident, storage, write::Sink as _},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn grows_and_refunds() {
    Capacity(8)
        .try_scope(|budget| {
            let mut owner = storage::Owned::try_allocate(&budget, 0).expect("empty owner");
            let ((), count) = Tracker::count(|| owner.try_reserve(&budget, 0).expect("no growth"));
            assert_eq!(count, 0);
            owner.try_reserve(&budget, 4).expect("initial storage");
            owner.write_slice(b"abc").expect("initialized prefix");
            let ((), count) = Tracker::resizes(|| owner.try_reserve(&budget, 8).expect("delta"));
            assert_eq!(count, 1);
            assert_eq!((owner.capacity(), budget.resident()), (8, 8));
            assert_eq!(owner.as_ref(), b"abc");
            owner.write_slice(b"de").expect("new spare bytes");
            let frozen = storage::Shared::<resident::State<'_>>::from(owner);
            assert_eq!(frozen.as_ref(), b"abcde");
            drop(frozen);
            assert_eq!(budget.resident(), 0);
        })
        .expect("resident domain");
}

#[test]
fn rejects_without_change() {
    Capacity(8)
        .try_scope(|budget| {
            let mut owner = storage::Owned::try_allocate(&budget, 4).expect("initial storage");
            owner.write_slice(b"abc").expect("initialized prefix");
            let pointer = owner.as_ref().as_ptr();
            assert!(matches!(
                owner.try_reserve(&budget, 9),
                Err(storage::AllocError::Budget(_))
            ));
            assert_eq!(
                Tracker::fail_after(0, || owner.try_reserve(&budget, 8)),
                Err(storage::AllocError::Exhausted(alloc::Exhausted))
            );
            assert!(matches!(
                owner.try_reserve(&budget, usize::MAX),
                Err(storage::AllocError::Capacity(_))
            ));
            assert_eq!((owner.as_ref().as_ptr(), owner.capacity()), (pointer, 4));
            assert_eq!((owner.as_ref(), budget.resident()), (&b"abc"[..], 4));
            owner.try_reserve(&budget, 8).expect("retry after refund");
            drop(owner);
            assert_eq!(budget.resident(), 0);
        })
        .expect("resident domain");
}

#[test]
fn retains_growth_domain() {
    let mut domains = (resident::Domain::new(), resident::Domain::new());
    region::Token::scope_pinned(Pin::new(&mut domains), |token, domains| {
        let (first, second) = domains.get_mut();
        let seed = first.try_budget(8, token.proof()).expect("first domain");
        let other = second.try_budget(1, token.proof()).expect("second domain");
        let mut owner = storage::Owned::try_allocate(&seed, 0).expect("empty owner");
        owner.try_reserve(&seed, 4).expect("bind first domain");
        owner.try_reserve(&other, 8).expect("grow original domain");
        assert_eq!((seed.resident(), other.resident()), (8, 0));
        drop(owner);
        assert_eq!(seed.resident(), 0);
    });
}

#[test]
fn transfers_charge() {
    Capacity(8)
        .try_scope(|budget| {
            let mut charge = budget.try_charge(8).expect("peak admission");
            let input = charge.try_split(3).expect("input debit");
            let error = charge.try_split(6).err().expect("exceeds remaining debit");
            let (required, room) = error.into_parts();
            assert_eq!((required.get(), room), (6, 5));
            assert_eq!((charge.capacity(), budget.resident()), (5, 8));

            let empty = charge.try_split(0).expect("empty debit");
            let (empty, allocs) =
                Tracker::count(|| storage::Owned::try_charge(empty).expect("empty storage"));
            assert_eq!((empty.capacity(), allocs), (0, 0));
            drop(empty);

            let output = charge.try_split(5).expect("entire remaining debit");
            assert_eq!((charge.capacity(), budget.available()), (0, 0));
            let mut owner = storage::Owned::try_charge(output).expect("admitted storage");
            owner.write_slice(b"hello").expect("initialized output");
            let frozen = storage::Shared::<resident::State<'_>>::from(owner);
            let retained = frozen.try_clone().expect("retain resident storage");
            drop((charge, input, frozen));
            assert_eq!((retained.as_ref(), budget.resident()), (&b"hello"[..], 5));
            drop(retained);
            assert_eq!(budget.resident(), 0);
        })
        .expect("resident domain");
}

#[test]
fn refunds_charge() {
    Capacity(8)
        .try_scope(|budget| {
            let mut charge = budget.try_charge(8).expect("peak admission");
            let output = charge.try_split(4).expect("output debit");
            let error = Tracker::fail_after(0, || storage::Owned::try_charge(output))
                .err()
                .expect("allocation failure");
            assert_eq!(error, storage::AllocError::Exhausted(alloc::Exhausted));
            assert_eq!((charge.capacity(), budget.resident()), (4, 4));
            let owner = storage::Owned::try_charge(charge).expect("remaining debit");
            drop(owner);
            assert_eq!(budget.resident(), 0);
        })
        .expect("resident domain");

    let Some(capacity) = (u32::MAX as usize).checked_add(1) else {
        return;
    };
    Capacity(capacity)
        .try_scope(|budget| {
            let charge = budget.try_charge(capacity).expect("wide debit");
            let (error, allocs) = Tracker::count(|| {
                storage::Owned::try_charge(charge)
                    .err()
                    .expect("capacity representation")
            });
            assert!(matches!(error, storage::AllocError::Capacity(error) if {
                let (required, room) = error.into_parts();
                (required.get(), room) == (capacity, u32::MAX as usize)
            }));
            assert_eq!((allocs, budget.resident()), (0, 0));
        })
        .expect("resident domain");
}
