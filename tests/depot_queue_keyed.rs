pub mod common;

use common::depot::queue::keyed::{Selected, Slots};
use o3::depot::{capacity::Count, queue::indexed::keyed, raw::KeySource as _};

#[test]
fn requeues_and_unlinks() {
    let mut slots = Slots::try_occupied(Count::new(4)).expect("four slots");
    slots.try_seed::<false>(0..3).expect("vacant members");
    assert_eq!(slots.try_seed::<true>([1]), Err(Slots::initial(1)));
    assert!(slots.queues::<true>().fifo().is_empty());

    let cursor = slots.queues::<false>().front().expect("first member");
    assert_eq!(cursor.key(), Slots::initial(0));
    cursor.move_to_back().move_to_back();
    let mut cursor = slots.queues::<false>().front().expect("rotated front");
    for index in [1, 2] {
        assert_eq!(cursor.key(), Slots::initial(index));
        cursor = Selected::unlink_step(cursor)
            .map_err(|cursor| cursor.key().index())
            .expect("cursor must have a successor");
    }
    assert_eq!(cursor.key(), Slots::initial(0));
    let tail = Selected::unlink_step(cursor)
        .err()
        .expect("a tail returns its original removal capability");
    tail.remove().release();
    assert!(slots.queues::<false>().fifo().is_empty());
}

#[test]
fn preserves_failed_state() {
    let mut slots = Slots::try_occupied(Count::new(3)).expect("three slots");
    slots.try_seed::<false>(0..3).expect("vacant members");
    let cursor = slots.queues::<false>().front().expect("first member");
    let cursor = keyed::Slot::try_vacant(cursor.release())
        .err()
        .expect("a member rejects insertion and returns its membership");
    assert_eq!(cursor.key(), Slots::initial(0));
    let vacant = keyed::Slot::try_new(cursor.remove().release())
        .err()
        .expect("a detached slot rejects removal and returns its vacancy");
    let cursor = vacant.push::<false>();
    assert_eq!(cursor.key(), Slots::initial(0));
    cursor.remove().push::<true>();
    slots.drain_order().expect("all members retained");
}

#[test]
fn transfers_between_roots() {
    for size in 1..=4 {
        let mut slots = Slots::try_occupied(Count::new(size as u32)).expect("slots");
        slots.try_seed::<false>(0..size).expect("vacant members");
        let mut cursor = slots.queues::<false>().front().expect("first member");
        for _ in 0..4096 {
            cursor = Selected::transfer(cursor);
            assert_eq!(cursor.key(), Slots::initial(0));
            cursor = Selected::transfer(cursor);
        }
        cursor.remove().push::<true>();
        assert!(slots.queues::<true>().fifo().is_empty());
        slots.drain_order().expect("all members retained");
    }
}
