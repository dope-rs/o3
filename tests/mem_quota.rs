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

    {
        let lease = Lease::<Child>::reserve_all(&ledger);
        assert_eq!(lease.remaining(), 1);
        assert_eq!(ledger.remaining(), 0);
    }
    assert_eq!(ledger.remaining(), 1);
}

#[test]
fn charges_acquired_item() {
    let ledger = Ledger::<Root>::new(1);
    let mut lease = Lease::<Child>::reserve_all(&ledger);
    drop(lease.take().expect("one admitted unit"));
    assert_eq!(lease.remaining(), 1);
    forget(lease.take().expect("uncharged exclusive loan"));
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
