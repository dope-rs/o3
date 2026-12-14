use std::{mem::forget, num::NonZero};

use crate::common::mem::{Child, Root};
use o3::mem::quota::Ledger;

#[test]
fn refunds_unused_quota() {
    let ledger = Ledger::<Root>::new(5);
    {
        let mut shared = ledger
            .reserve::<Root>(NonZero::new(4).expect("four is nonzero"), true)
            .expect("ledger begins with five units");
        assert_eq!(ledger.remaining(), 1);

        {
            let mut child = shared.item().lease_up::<Child>(2);
            child.take().expect("one admitted unit").commit();
            assert_eq!(*child.item(), 1);
        }

        assert_eq!(shared.item().remaining(), 2);
        // SAFETY: one further reserved unit was consumed directly; no child lease remains.
        shared.limit(1);
        assert_eq!(shared.item().remaining(), 1);
        assert_eq!(ledger.remaining(), 1);
    }
    assert_eq!(ledger.remaining(), 2);
}

#[test]
fn preserves_reservations() {
    let ledger = Ledger::<Root>::new(3);
    assert!(
        ledger
            .reserve::<Root>(NonZero::new(5).expect("five is nonzero"), false)
            .is_none()
    );
    assert_eq!(ledger.remaining(), 3);

    {
        let mut lease = ledger.lease_up::<Child>(8);
        assert_eq!(*lease.item(), 3);
        lease.take().expect("first admitted unit").commit();
        lease.take().expect("second admitted unit").commit();
    }
    assert_eq!(ledger.remaining(), 1);

    let mut lease = ledger.lease_up::<Child>(usize::MAX);
    assert_eq!(ledger.remaining(), 0);
    assert!(lease.take().is_some());
    assert_eq!(*lease.item(), 1);
    lease.take().expect("acquisition succeeded").commit();
    assert_eq!(*lease.item(), 0);
    assert!(lease.take().is_none());
}

#[test]
fn debits_before_reentry() {
    let mut ledger = Ledger::<Root>::new(3);
    assert!(ledger.admit().is_some());
    ledger.admit().expect("item acquired").commit();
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
    assert!(ledger.admit().is_none());
}

#[test]
fn returns_full_width() {
    let source = Ledger::<Root>::new(usize::MAX);
    let other = Ledger::<Root>::new(7);
    for (ledger, debit, left) in [(&other, true, 6), (&source, false, usize::MAX)] {
        let only = ledger
            .reserve::<Child>(NonZero::<usize>::MIN, debit)
            .expect("one");
        assert_eq!(only.item().remaining(), 0);
        assert_eq!(ledger.remaining(), left);
        drop(only);
        assert_eq!(ledger.remaining(), left);
    }
    let other = Ledger::<Root>::new(7);
    {
        let shared = source.share_up::<Child>(usize::MAX);
        assert_eq!(source.remaining(), 0);
        {
            let tail = shared.item().lease_up::<Child>(1);
            assert_eq!(*tail.item(), 1);
            {
                let first = shared.item().lease_up::<Child>(usize::MAX);
                assert_eq!(*first.item(), usize::MAX - 1);
                assert_eq!(shared.item().remaining(), 0);
            }
            assert_eq!(shared.item().remaining(), usize::MAX - 1);
        }
        assert_eq!(shared.item().remaining(), usize::MAX);
    }
    assert_eq!(source.remaining(), usize::MAX);
    assert_eq!(other.remaining(), 7);
}

#[test]
fn returns_measured() {
    let one = NonZero::<usize>::MIN;
    let ledger = Ledger::<()>::new(usize::MAX);
    let other = Ledger::<()>::new(1);
    assert_eq!((ledger.remaining(), other.remaining()), (usize::MAX, 1));
    let amount = NonZero::new(usize::MAX - 1).expect("positive first portion");
    let first = ledger.try_acquire(amount).expect("first portion fits");
    let reserved = other.try_acquire(one).expect("other ledger's unit fits");
    assert_eq!(*first.item(), amount);
    assert!(matches!(ledger.try_acquire(amount), Err(error) if error.into_parts() == (amount, 1)));
    assert_eq!(ledger.remaining(), 1);
    let last = ledger.try_acquire(one).expect("last unit fits");
    let empty = Ledger::<()>::new(0);
    for (source, request) in [(&ledger, one), (&empty, NonZero::<usize>::MAX)] {
        let Err(error) = source.try_acquire(request) else {
            panic!("no credit");
        };
        assert_eq!(error.into_parts(), (request, 0));
        assert_eq!(source.remaining(), 0);
    }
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
