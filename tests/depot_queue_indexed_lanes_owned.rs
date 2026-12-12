use o3::depot::array::Index;
pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::cell::Cell;

use common::{Counted, Owner, alloc::system::Tracker, depot::index::key::Id};
use o3::depot::{map, queue::indexed::lanes};

#[test]
fn destinations_are_exact() {
    let drops = Cell::new(Some(0));
    let first = Id::try_new(0, 1).expect("identity components fit");
    let second = Id::try_new(1, 1).expect("identity components fit");
    let ready = Index::at::<0>();
    let waiting = Index::at::<1>();
    let mut table = (lanes::Table::<Id<'static>, Owner<'_>, 2>::try_new(map::Plan::fixed::<2>()))
        .expect("the two-slot lane transition table must allocate");
    table
        .try_vacant(first)
        .expect("first key is vacant")
        .insert(Owner {
            drops: Counted(&drops),
            value: 7,
        })
        .move_to_back(ready);
    table
        .try_vacant(second)
        .expect("second key is vacant")
        .insert(Owner {
            drops: Counted(&drops),
            value: 11,
        })
        .move_to_back(ready);

    let removed = Tracker::assert_idle(|| {
        let mut front = table.front(ready).expect("ready lane has its first entry");
        let value = front.get_mut();
        assert_eq!(value.value, 7);
        value.value = 9;
        let stale = Id::try_new(0, 2).expect("identity components fit");
        assert!(table.try_vacant(stale).is_err());
        assert_eq!(drops.get(), Some(0));

        let mut front = table
            .front(ready)
            .expect("ready lane retains its first entry");
        assert!(front.key() == first);
        front.move_to_back(waiting);
        assert!(table.front(ready).map(|front| front.key()) == Some(second));
        assert!(table.front(waiting).map(|front| front.key()) == Some(first));

        table
            .front(ready)
            .expect("ready lane retains its second entry")
            .idle();

        let front = table
            .front(waiting)
            .expect("waiting lane retains its first entry");
        front.remove().value
    });
    assert_eq!(removed, 9);
    assert!(table.is_vacant(ready));
    assert!(table.is_vacant(waiting));
    assert!(table.occupied(second).map(|entry| entry.lane()) == Some(None));
    assert!(table.try_vacant(first).is_ok());
    assert_eq!(drops.get(), Some(1));
    let seen = Tracker::assert_idle(|| {
        let entry = table
            .occupied(second)
            .expect("the retained key must remain occupied");
        entry.remove().value
    });
    assert_eq!(seen, 11);
    assert_eq!(drops.get(), Some(2));
    assert_eq!(table.len(), 0);
}

#[test]
fn idle_retains_slot() {
    let keys = [0, 1, 2, 3].map(|index| Id::try_new(index, 1).expect("identity components fit"));
    let ready = Index::at::<0>();
    let waiting = Index::at::<1>();
    let mut table = (lanes::Table::<Id<'static>, u8, 2>::try_new(map::Plan::fixed::<4>()))
        .expect("the four-slot lane table must allocate");
    for (value, key) in keys.into_iter().enumerate() {
        let mut slot = table
            .try_vacant(key)
            .expect("key is vacant")
            .insert(value as u8);
        if value < 3 {
            slot.move_to_back(ready);
        } else {
            slot.idle();
            assert!(slot.lane().is_none());
        }
    }
    assert!(table.back(ready) == Some(keys[2]));
    assert!(table.is_vacant(waiting));

    let mut middle = table.occupied(keys[1]).expect("middle row is occupied");
    middle.idle();
    assert!(middle.lane().is_none());
    middle.idle();
    assert!(middle.lane().is_none());
    assert_eq!(*middle.get_mut(), 1);
    middle.move_to_back(waiting);
    assert!(middle.lane() == Some(waiting));
    middle.idle();
    middle.move_to_back(waiting);
    assert!(table.front(waiting).map(|front| front.key()) == Some(keys[1]));
    assert!(table.back(waiting) == Some(keys[1]));

    let mut never = table.occupied(keys[3]).expect("unqueued row is occupied");
    never.move_to_back(ready);
    let mut head = table.front(ready).expect("ready lane has its first entry");
    assert!(head.key() == keys[0]);
    head.idle();
    assert!(head.lane().is_none());
    head.move_to_back(ready);

    let order = [2, 3, 0].map(|expected| {
        let front = table.front(ready).expect("ready lane retains its order");
        assert!(front.key() == keys[expected]);
        front.remove()
    });
    assert_eq!(order, [2, 3, 0]);
    assert!(table.is_vacant(ready));
    assert_eq!(table.len(), 1);
    assert_eq!(table.occupied(keys[1]).map(|entry| entry.remove()), Some(1));
}
