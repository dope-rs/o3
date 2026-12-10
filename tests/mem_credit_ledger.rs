use std::{mem, num::NonZero};

use o3::mem::credit::Ledger;

#[test]
fn returns_full_width() {
    let one = NonZero::<usize>::MIN;
    let ledger = Ledger::new(usize::MAX);
    let other = Ledger::new(1);
    assert_eq!(
        (ledger.limit(), ledger.available()),
        (usize::MAX, usize::MAX)
    );
    let amount = NonZero::new(usize::MAX - 1).expect("positive first portion");
    let first = ledger.try_acquire(amount).expect("first portion fits");
    let reserved = other.try_acquire(one).expect("other ledger's unit fits");
    assert_eq!(*first.item(), amount);
    assert!(matches!(ledger.try_acquire(amount), Err(error) if error.into_parts() == (amount, 1)));
    assert_eq!(ledger.available(), 1);
    let last = ledger.try_acquire(one).expect("last unit fits");
    assert!(matches!(ledger.try_acquire(one), Err(error) if error.into_parts() == (one, 0)));
    drop(first);
    assert_eq!((ledger.available(), other.available()), (usize::MAX - 1, 0));
    drop(reserved);
    assert_eq!((ledger.available(), other.available()), (usize::MAX - 1, 1));
    drop(last);
    assert_eq!(ledger.available(), usize::MAX);
    mem::forget(ledger.try_acquire(one).expect("one unit fits"));
    drop(ledger.try_acquire(amount).expect("unforgotten credit fits"));
    assert_eq!(ledger.available(), usize::MAX - 1);
}

#[test]
fn rejects_empty_ledger() {
    let ledger = Ledger::new(0);
    let Err(error) = ledger.try_acquire(NonZero::<usize>::MAX) else {
        panic!("no credit");
    };
    assert_eq!(error.into_parts(), (NonZero::<usize>::MAX, 0));
    assert_eq!(ledger.available(), 0);
}
