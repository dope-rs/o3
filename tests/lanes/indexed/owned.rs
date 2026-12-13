use std::{cell::Cell, iter};

use crate::common::depot::queue::indexed::slab::{READY, WAITING};
use crate::common::{Counted, Order, Owner, alloc::system::Tracker, depot::index::identity::Id};
use o3::depot::{array::Index, map, queue::indexed::lanes};

#[test]
fn destinations_are_exact() {
    let drops = Cell::new(Some(0));
    let [first, second] = [0, 1].map(|index| Id::try_new(index, 1).expect("key"));
    let mut table = lanes::Table::<_, _, 2>::try_new(map::Plan::fixed::<2>()).expect("two rows");
    for (key, value) in [(first, 7), (second, 11)] {
        let slot = table.try_vacant(key).expect("vacant");
        let owner = Owner {
            drops: Counted(&drops),
            value,
        };
        slot.insert(owner).move_to_back(READY);
    }

    let limit = table.limit();
    let mut indices = iter::once(limit).chain(0..limit);
    let removed = Tracker::assert_idle(|| {
        let mut front = table.front(READY).expect("first");
        let value = front.get_mut();
        assert_eq!(value.value, 7);
        value.value = 9;
        let stale = Id::try_new(0, 2).expect("identity components fit");
        assert!(table.try_vacant(stale).is_err());
        assert_eq!(drops.get(), Some(0));

        let mut front = table.front(READY).expect("first");
        assert_eq!(front.key(), first);
        front.move_to_back(WAITING);
        assert_eq!(table.front(WAITING).expect("waiting").key(), first);
        let mut peer = table.front(READY).expect("second");
        assert_eq!(peer.key(), second);
        peer.idle();

        assert_eq!(table.front(WAITING).expect("waiting").key(), first);
        let front = table.scan(&mut indices).expect("waiting row");
        assert_eq!(front.key(), first);
        assert_eq!(front.lane(), Some(WAITING));
        front.remove().value
    });
    assert_eq!(removed, 9);
    assert!(table.is_vacant(READY));
    assert!(table.is_vacant(WAITING));
    assert!(table.occupied(second).expect("peer").lane().is_none());
    assert!(table.try_vacant(first).is_ok());
    assert_eq!(drops.get(), Some(1));
    let seen = Tracker::assert_idle(|| {
        assert!(table.scan(iter::once(0)).is_none());
        let entry = table.scan(&mut indices).expect("idle row");
        assert_eq!(entry.key(), second);
        entry.remove().value
    });
    assert_eq!(seen, 11);
    assert_eq!(drops.get(), Some(2));
    assert_eq!(table.len(), 0);
}

#[test]
fn due_owns_row() {
    use o3::depot::{heap::keyed::Table, queue::links, raw::Proof};
    let plan = map::Plan::fixed::<2>();
    let mut rows = lanes::Table::<Id<'_>, u8, 1>::try_new(plan)
        .expect("rows")
        .try_lanes(plan.capacity())
        .expect("side");
    let mut heap = Table::<links::Index, u8>::try_new(plan.capacity()).expect("heap");
    for index in [1, 0] {
        let key = Id::try_new(index, 7).expect("key");
        let (map::Entry::Vacant(slot), side) = lanes::Position::entry(&mut rows, key).expect("key")
        else {
            unreachable!("vacant")
        };
        let physical = links::Index::from(&slot);
        slot.insert(index as u8).move_to_back(Index::at::<0>());
        side.lane().vacant().expect("side").append(index);
        Table::vacant(unsafe { Proof::vacant(&mut heap, physical) }).insert(3);
    }
    for index in [0, 1] {
        let (physical, priority) = heap.minimum().expect("due").remove();
        let (slot, side) =
            lanes::Position::adopt(unsafe { Proof::initialized((&mut rows, physical)) });
        assert_eq!(slot.key(), Id::try_new(index, 7).expect("same epoch"));
        assert_eq!(priority, 3);
        assert_eq!(side.lane().pop_front(), Some(index));
        assert_eq!(slot.remove(), index as u8);
    }
    assert!(rows.is_empty() && heap.is_empty());
}

#[test]
fn idle_retains_slot() {
    let keys = [0, 1, 2, 3].map(|index| Id::try_new(index, 1).expect("identity components fit"));
    let mut table = lanes::Table::<_, u8, 2>::try_new(map::Plan::fixed::<4>()).expect("four rows");
    for (value, key) in (0..).zip(keys) {
        let mut slot = table.try_vacant(key).expect("vacant").insert(value);
        if value < 3 {
            slot.move_to_back(READY);
        } else {
            slot.idle();
            assert!(slot.lane().is_none());
        }
    }
    assert_eq!(table.back(READY), Some(keys[2]));
    assert!(table.is_vacant(WAITING));

    let mut middle = table.occupied(keys[1]).expect("middle row is occupied");
    for _ in 0..2 {
        middle.idle();
        assert!(middle.lane().is_none());
    }
    assert_eq!(*middle.get_mut(), 1);
    middle.move_to_back(WAITING);
    assert_eq!(middle.lane(), Some(WAITING));
    middle.idle();
    middle.move_to_back(WAITING);
    assert_eq!(table.front(WAITING).expect("middle").key(), keys[1]);
    assert_eq!(table.back(WAITING), Some(keys[1]));

    table.occupied(keys[3]).expect("idle").move_to_back(READY);
    let mut head = table.front(READY).expect("head");
    assert_eq!(head.key(), keys[0]);
    head.idle();
    assert!(head.lane().is_none());
    head.move_to_back(READY);

    for (key, value) in [(keys[2], 2), (keys[3], 3), (keys[0], 0)] {
        let front = table.front(READY).expect("ready");
        assert_eq!(front.key(), key);
        assert_eq!(front.remove(), value);
    }
    assert!(table.is_vacant(READY));
    assert_eq!(table.len(), 1);
    assert_eq!(table.occupied(keys[1]).expect("middle").remove(), 1);
}

#[test]
fn withdraws_selected_row() {
    let order = Cell::new(Some(0));
    let first = Id::try_new(0, 4).expect("first key");
    let second = Id::try_new(1, 5).expect("second key");
    let lane = Index::at::<0>();
    let mut table = lanes::Table::<_, _, 1>::try_new(map::Plan::fixed::<2>()).expect("rows");
    for (key, value) in [(first, 1), (second, 2)] {
        let slot = table.try_vacant(key).expect("vacant");
        slot.insert(Order(&order, value)).move_to_back(lane);
    }
    let selected = table.front(lane).expect("first row");
    assert_eq!(selected.get().1, 1);
    let (value, vacancy) = selected.take();
    assert_eq!(vacancy.key(), first);
    assert_eq!(order.get(), Some(0));
    drop(value);
    let mut next = vacancy.insert(Order(&order, 3));
    assert!(next.lane().is_none());
    next.move_to_back(lane);
    let (peer, _) = table.front(lane).expect("peer").take();
    assert_eq!(peer.1, 2);
    assert!(table.get(second).is_none());
    assert_eq!(table.len(), 1);
    assert_eq!(table.front(lane).expect("successor").key(), first);
    drop(peer);
    drop(table);
    assert_eq!(order.get(), Some(123));
}
