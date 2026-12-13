pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::array;

use common::{
    alloc::system::Tracker,
    depot::queue::indexed::slab::{Domain, READY, WAITING},
};
use o3::depot::{capacity, queue::indexed::slab};

#[test]
fn restores_last_generation() {
    let mut queue = Domain::try_lanes::<(), 1, 3>().expect("three slots");
    let key = Domain::enqueue(&mut queue, READY, 7).expect("slot");
    for value in 8..12 {
        let (previous, pending) = queue.try_entry(key).expect("live").take(READY);
        assert_eq!(previous + 1, value);
        Tracker::assert_idle(|| pending.restore(value));
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.available(), 2);
        assert_eq!(queue.front_pair(READY), Some((key, &value)));
    }
    assert_eq!(queue.try_entry(key).expect("last").take(READY).0, 11);
    assert_eq!(queue.len(), 0);
    assert_eq!(queue.available(), 2);
    assert!(matches!(queue.try_entry(key),
        Err(slab::Error::Retired { key: actual, .. }) if actual == key));
}

#[test]
fn retires_extracted_slot() {
    let mut queue = Domain::try_lanes::<(), 3, 3>().expect("three slots");
    let entry = queue.vacant().expect("slot").select(READY).insert(1);
    let key = entry.key();
    assert_eq!(entry.take(READY).0, 1);
    assert_eq!(queue.available(), 3);
    let current = Domain::enqueue(&mut queue, WAITING, 2).expect("reuse");
    assert_eq!(current.index(), key.index());
    assert_eq!(Some(current.generation()), key.generation().checked_add(1));
    assert!(matches!(queue.try_entry(key),
        Err(slab::Error::Generation { actual, .. }) if actual == current.generation()));
}

#[test]
fn selects_ordered_policy() {
    let mut queue = Domain::try_lanes::<(), 3, 3>().expect("three slots");
    let waiting = Domain::enqueue(&mut queue, WAITING, 20).expect("slot");
    let order = [
        (READY, String::from("ready")),
        (WAITING, String::from("waiting")),
    ];
    let (selected, count) = Tracker::count(|| queue.select(order));
    assert_eq!(count, 0);
    let (policy, entry) = selected.expect("waiting");
    assert_eq!(policy, "waiting");
    assert_eq!(entry.key(), waiting);

    let ready = Domain::enqueue(&mut queue, READY, 10).expect("slot");
    let order = [(READY, 1), (WAITING, 2)];
    for (lane, key, value) in [(1, ready, 10), (2, waiting, 20)] {
        let (policy, entry) = queue.select(order).expect("nonempty");
        assert_eq!(policy, lane);
        assert_eq!(entry.key(), key);
        assert_eq!(entry.remove(), value);
    }
    assert!(queue.select(order).is_none());
}

#[test]
fn owned_alloc_is_exact() {
    const CAPACITY: usize = 257;
    const ALLOCATION_BYTES: usize = 5_160;

    let (queue, alloc) = Tracker::measure(|| {
        slab::Slab::<u64, Domain>::try_from(capacity::Count::new(CAPACITY as u32))
    });
    assert_eq!(alloc, [1, ALLOCATION_BYTES, 0, 0]);
    let mut queue = queue.expect("the owned FIFO must allocate");

    Tracker::assert_idle(|| {
        let slots: [_; CAPACITY] =
            array::from_fn(|index| queue.vacant().expect("vacancy").insert(index as u64).key());
        for (index, slot) in slots.into_iter().enumerate() {
            let entry = queue.entry(slot).expect("occupied");
            assert_eq!(*entry.as_ref(), index as u64);
            if index & 1 == 0 {
                assert_eq!(entry.remove(), index as u64);
            }
        }
        while queue.pop_front().is_some() {}
        assert!(queue.is_empty());
    });

    let ((), alloc) = Tracker::measure(move || {
        assert_eq!(queue.available(), CAPACITY);
        assert!(queue.is_empty());
    });
    assert_eq!(alloc, [0, 0, 1, ALLOCATION_BYTES]);
}
