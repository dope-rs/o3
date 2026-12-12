pub mod common;

use std::{mem::forget, num::NonZero};

use common::mem::{Child, Root};
use o3::mem::quota::{Lease, Ledger};
use o3::mem::{self, lease};

#[test]
fn refunds_unused_quota() {
    let ledger = Ledger::<Root>::new(5);
    {
        let mut shared = mem::raw::Shared::<Root, lease::Open>::reserve(
            &ledger,
            NonZero::new(4).expect("four is nonzero"),
            true,
        )
        .expect("ledger begins with five units");
        assert_eq!(ledger.remaining(), 1);

        {
            let mut child = shared.lease_up_to::<Child>(2);
            child.take().expect("one admitted unit").commit();
            assert_eq!(child.remaining(), 1);
        }

        assert_eq!(shared.remaining(), 2);
        // SAFETY: one further reserved unit was consumed directly; no child lease remains.
        unsafe { shared.settle(1) };
        assert_eq!(shared.remaining(), 1);
        assert_eq!(ledger.remaining(), 1);
    }
    assert_eq!(ledger.remaining(), 2);
}

#[test]
fn preserves_reservations() {
    let ledger = Ledger::<Root>::new(3);
    assert!(
        mem::raw::Shared::<Root, lease::Open>::reserve(
            &ledger,
            NonZero::new(5).expect("five is nonzero"),
            false,
        )
        .is_none()
    );
    assert_eq!(ledger.remaining(), 3);

    {
        let mut lease = Lease::<Child>::reserve_up(&ledger, 8);
        assert_eq!(lease.remaining(), 3);
        lease.take().expect("first admitted unit").commit();
        lease.take().expect("second admitted unit").commit();
    }
    assert_eq!(ledger.remaining(), 1);

    let mut lease = Lease::<Child>::reserve_all(&ledger);
    assert_eq!(ledger.remaining(), 0);
    assert!(lease.take().is_some());
    assert_eq!(lease.remaining(), 1);
    lease.take().expect("acquisition succeeded").commit();
    assert_eq!(lease.remaining(), 0);
    assert!(lease.take().is_none());
}

#[test]
fn debits_before_reentry() {
    let ledger = Ledger::<Root>::new(2);
    let first = ledger.open().expect("outer reservation");
    assert_eq!(ledger.remaining(), 1);
    let second = ledger.open().expect("nested reservation");
    assert_eq!(ledger.remaining(), 0);
    assert!(ledger.take().is_err());
    drop(second);
    assert_eq!(ledger.remaining(), 1);
    ledger.take().expect("refunded nested unit");
    drop(first);
    assert_eq!(ledger.remaining(), 1);
    let (_, ()) = ledger.open().expect("refunded outer unit").into_parts();
    assert_eq!(ledger.remaining(), 0);
    assert!(ledger.open().is_none());
}

#[test]
fn returns_full_width() {
    let source = Ledger::<Root>::new(usize::MAX);
    let other = Ledger::<Root>::new(7);
    {
        let empty =
            mem::raw::Shared::<Child, lease::Open>::reserve(&source, NonZero::<usize>::MIN, false)
                .expect("zero quota fits");
        assert_eq!(empty.remaining(), 0);
        assert_eq!(source.remaining(), usize::MAX);
    }
    {
        let shared = mem::raw::Shared::<Child>::reserve_all(&source);
        assert_eq!(source.remaining(), 0);
        {
            let tail = shared.lease_up_to::<Child>(1);
            assert_eq!(tail.remaining(), 1);
            {
                let first = shared.lease_up_to::<Child>(usize::MAX);
                assert_eq!(first.remaining(), usize::MAX - 1);
                assert_eq!(shared.remaining(), 0);
            }
            assert_eq!(shared.remaining(), usize::MAX - 1);
        }
        assert_eq!(shared.remaining(), usize::MAX);
    }
    assert_eq!(source.remaining(), usize::MAX);
    assert_eq!(other.remaining(), 7);
}

#[test]
fn returns_measured() {
    let one = NonZero::<usize>::MIN;
    let ledger = Ledger::<(), usize>::bounded(usize::MAX);
    let other = Ledger::<(), usize>::bounded(1);
    assert_eq!(
        (ledger.limit(), ledger.remaining()),
        (usize::MAX, usize::MAX)
    );
    let amount = NonZero::new(usize::MAX - 1).expect("positive first portion");
    let first = ledger.try_acquire(amount).expect("first portion fits");
    let reserved = other.try_acquire(one).expect("other ledger's unit fits");
    assert_eq!(*first.item(), amount);
    assert!(matches!(ledger.try_acquire(amount), Err(error) if error.into_parts() == (amount, 1)));
    assert_eq!(ledger.remaining(), 1);
    let last = ledger.try_acquire(one).expect("last unit fits");
    assert!(matches!(ledger.try_acquire(one), Err(error) if error.into_parts() == (one, 0)));
    drop(first);
    assert_eq!((ledger.remaining(), other.remaining()), (usize::MAX - 1, 0));
    drop(reserved);
    assert_eq!((ledger.remaining(), other.remaining()), (usize::MAX - 1, 1));
    drop(last);
    assert_eq!(ledger.remaining(), usize::MAX);
    forget(ledger.try_acquire(one).expect("one unit fits"));
    drop(ledger.try_acquire(amount).expect("unforgotten credit fits"));
    assert_eq!(ledger.remaining(), usize::MAX - 1);
}

#[test]
fn rejects_empty_ledger() {
    let ledger = Ledger::<(), usize>::bounded(0);
    let Err(error) = ledger.try_acquire(NonZero::<usize>::MAX) else {
        panic!("no credit");
    };
    assert_eq!(error.into_parts(), (NonZero::<usize>::MAX, 0));
    assert_eq!(ledger.remaining(), 0);
}
