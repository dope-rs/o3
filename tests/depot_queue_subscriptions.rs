pub mod common;

use std::num::NonZero;

use common::alloc::system::Tracker;
use o3::{
    base::cell::region,
    depot::queue::resident::{
        self, Conflict, Refusal, Registry,
        Step::{Idle, Item},
        Subscription, fifo,
    },
    mem::quota::{Admission, Ledger},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn parked_lease() -> Result<(), resident::Error> {
    let table = resident::Table::try_new(3, 3)?;
    let peer = resident::Table::try_new(4, 1)?;
    assert!(
        matches!(table.try_slot(usize::MAX), Err(e) if e.index == usize::MAX && e.capacity == 3)
    );
    let a = table.try_slot(1).expect("first");
    let b = table.try_slot(0).expect("last");
    let x = a.try_register(8).expect("register");
    let middle = table.try_slot(2).expect("middle");
    let _lease = middle.try_register(7).expect("register");
    let y = b.try_register(9).expect("register");
    assert_eq!(middle.take(), Some(7));
    a.try_rearm(&x, 10).expect("replace");
    assert_eq!(a.try_rearm(&y, 11), Err(Conflict::Active));
    assert_eq!(
        peer.try_slot(0).expect("peer").try_rearm(&y, 12),
        Err(Conflict::Active)
    );
    let mut credit = Ledger::<()>::new(0);
    table.begin_drain();
    assert_eq!(a.try_rearm(&y, 13), Err(Conflict::Draining));
    assert!(matches!(table.drain_one(&credit), Admission::Exhausted));
    credit.reset(2);
    assert!(matches!(table.drain_one(&credit), Admission::Item(10)));
    assert_eq!(a.take(), None);
    drop(y);
    assert!(matches!(table.drain_one(&credit), Admission::Empty));
    assert_eq!(credit.remaining(), 1);
    assert!(matches!(a.try_register(15), Err(Conflict::Occupied)));
    a.try_rearm(&x, 16).expect("parked");
    assert_eq!(a.take(), Some(16));
    drop(x);
    drop(a.try_register(17).expect("reuse"));
    assert!(!table.has_waiters());
    Ok(())
}

#[test]
fn scoped_lanes() -> Result<(), resident::Error> {
    region::Seed::scope(&mut (), |seed, ()| {
        let scope = fifo::Scope::new(NonZero::<usize>::MIN.saturating_add(2), seed);
        let lanes = resident::Lanes::try_new(0, scope)?;
        let table = resident::Scoped::try_new(7, &lanes)?;
        for i in 1..=2 {
            let lane = lanes.try_index(i).expect("lane");
            let slot = table.slot(fifo::Compact::try_from(lane).expect("data"));
            assert_eq!((*slot.owner(), slot.index()), (7, i - 1));
            let _reg = slot.try_register(i).expect("keep");
            assert_eq!(slot.take(), Some(i));
        }
        Ok(())
    })
}

#[test]
fn epoch_cursor() -> Result<(), Refusal> {
    let book = Registry::try_new(2).expect("pair");
    let peer = Registry::try_new(0).expect("empty");
    let [mut a, mut b, mut c] = [const { Subscription::new() }; 3];
    book.try_keep(&mut a, 1)?;
    assert_eq!(peer.try_keep(&mut a, 3), Err(Refusal::Active));
    assert_eq!(peer.try_keep(&mut c, 4), Err(Refusal::Full));
    book.publish();
    book.try_keep(&mut b, 2)?;
    assert_eq!(book.try_keep(&mut c, 4), Err(Refusal::Full));
    assert_eq!(book.step(), Some(Item(1)));
    assert_eq!(book.step(), Some(Idle));
    assert_eq!(book.step(), None);
    book.publish();
    assert_eq!(book.step(), Some(Idle));
    assert_eq!(book.step(), Some(Item(2)));

    book.try_keep(&mut a, 1)?;
    book.try_keep(&mut b, 2)?;
    for (update, steps) in [
        (Some(3), [Item(3), Item(2)]),
        (None, [Idle, Idle]),
        (Some(4), [Item(4), Idle]),
    ] {
        if let Some(value) = update {
            book.try_keep(&mut a, value)?;
        }
        book.publish();
        for step in steps {
            assert_eq!(book.step(), Some(step));
        }
        assert_eq!(book.step(), None);
    }

    book.try_keep(&mut a, 1)?;
    book.try_keep(&mut b, 2)?;
    book.publish();
    assert_eq!(book.step(), Some(Item(1)));
    book.try_keep(&mut a, 5)?;
    book.publish();
    drop(b);
    book.try_keep(&mut c, 6)?;
    assert_eq!(book.step(), Some(Item(5)));
    assert_eq!(book.step(), Some(Idle));
    assert_eq!(book.step(), None);
    book.publish();
    drop(a);
    assert_eq!(book.step(), Some(Item(6)));
    assert!(!book.has_pending());
    assert_eq!(book.step(), None);
    let mut next = Subscription::new();
    book.try_keep(&mut c, 7)?;
    book.try_keep(&mut next, 8)?;
    book.publish();
    drop(c);
    assert_eq!(book.step(), Some(Item(8)));
    assert_eq!(book.step(), None);
    assert!(!book.has_pending());
    book.publish();
    book.publish();
    drop(next);
    assert!(!book.has_pending());

    let book = Registry::try_new(3).expect("triple");
    let [mut a, mut b, mut later] = [const { Subscription::new() }; 3];
    book.try_keep(&mut a, 1)?;
    book.try_keep(&mut b, 2)?;
    book.publish();
    assert_eq!(book.step(), Some(Item(1)));
    book.publish();
    book.try_keep(&mut a, 11)?;
    book.publish();
    book.try_keep(&mut later, 3)?;
    for step in [Item(2), Idle, Item(11), Idle, Idle] {
        assert_eq!(book.step(), Some(step));
    }
    assert_eq!(book.step(), None);
    Ok(())
}

#[test]
fn recycles_subscription() -> Result<(), Refusal> {
    let (book, build) = Tracker::counts(|| Registry::<usize>::try_new(1));
    assert_eq!(build, [1, 0]);
    let book = book.expect("one slot");
    Tracker::assert_idle(|| {
        for pending in [0, 2] {
            let mut lease = Subscription::new();
            book.try_keep(&mut lease, 1)?;
            book.try_keep(&mut lease, 2)?;
            book.publish();
            assert_eq!(book.step(), Some(Item(2)));
            assert_eq!(book.step(), None);
            book.try_keep(&mut lease, 3)?;
            for _ in 0..pending {
                book.publish();
            }
        }
        assert!(!book.has_pending());
        let mut next = Subscription::new();
        book.try_keep(&mut next, 4)?;
        assert!(!book.has_pending());
        assert_eq!(book.step(), None);
        book.publish();
        assert_eq!(book.step(), Some(Item(4)));
        assert_eq!(book.step(), None);
        Ok::<_, Refusal>(())
    })?;
    assert_eq!(Tracker::counts(|| drop(book)).1, [0, 1]);
    Ok(())
}
