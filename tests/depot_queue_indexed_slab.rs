pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::collections::VecDeque;

use common::{
    alloc::system::Tracker,
    depot::{
        model::Lcg,
        queue::indexed::slab::{Domain, READY, Tag, WAITING},
    },
};
use o3::depot::{
    capacity,
    queue::{indexed::slab, tagged},
};

#[test]
fn generation_routes_value() {
    let (cell, calls) = Tracker::count(Domain::try_lanes::<Tag, { u32::MAX }, 3>);
    assert_eq!(calls, 1);
    let mut cell = cell.expect("three slots");

    Tracker::assert_idle(|| {
        let [first, second] =
            [10, 20].map(|value| Domain::enqueue(&mut cell, READY, value).expect("slot"));
        assert_eq!((cell.len(), cell.available()), (2, 1));
        assert!(!cell.is_empty() && !cell.is_full());
        assert_eq!(*cell.try_entry(second).expect("second").as_ref(), 20);
        assert_eq!(cell.front_pair(READY), Some((first, &10)));

        let ((), entry) = cell.select([(READY, ())]).expect("first ready entry");
        assert_eq!(entry.key(), first);
        assert_eq!(*entry.as_ref(), 10);
        assert_eq!(entry.remove(), 10);
        assert_eq!(cell.select([(READY, ())]).expect("second").1.key(), second);
        let entry = cell.try_entry(second).expect("live second entry");
        assert_eq!(entry.remove(), 20);
        assert!(cell.is_empty());
    });
}

#[test]
fn removal_retires_key() {
    let mut cell = Domain::try_lanes::<Tag, { u32::MAX }, 2>().expect("two slots");
    let [stale, next] = [7, 8].map(|value| Domain::enqueue(&mut cell, READY, value).expect("slot"));
    assert_eq!(cell.try_entry(stale).expect("first").remove(), 7);
    assert_eq!(cell.front_pair(READY), Some((next, &8)));
    assert!(matches!(
        cell.try_entry(stale),
        Err(slab::Error::Free { key, actual })
            if key == stale && Some(actual) == stale.generation().checked_add(1)
    ));

    let current = Domain::enqueue(&mut cell, READY, 9).expect("reuse");
    assert_eq!(current.index(), stale.index());
    assert_ne!(current, stale);
    assert!(matches!(
        cell.try_entry(stale),
        Err(slab::Error::Generation { key, actual })
            if key == stale && actual == current.generation()
    ));
    assert_eq!(*cell.try_entry(current).expect("current").as_ref(), 9);
}

#[test]
fn classifies_index() {
    let mut source =
        slab::Slab::<usize, Tag>::try_from(capacity::Count::new(2)).expect("source allocation");
    assert_eq!(*source.vacant().expect("first slot").insert(1).as_ref(), 1);
    let key = source.vacant().expect("second slot").insert(2).key();

    for count in 0..=2 {
        let capacity = capacity::Count::new(count);
        let mut target = slab::Slab::<usize, Tag>::try_from(capacity).expect("target allocation");
        assert!(target.entry(key).is_none());
        if count <= key.index().raw() {
            assert!(matches!(target.try_entry(key),
                Err(slab::Error::Index { key: actual, capacity: bound })
                    if actual == key && bound == capacity));
        } else {
            assert!(matches!(target.try_entry(key),
                Err(slab::Error::Uninit { key: actual, initialized: 0 })
                    if actual == key));
            let first = target.vacant().expect("first target slot").insert(3);
            assert_eq!(*first.as_ref(), 3);
            assert!(matches!(target.try_entry(key),
                Err(slab::Error::Uninit { key: actual, initialized: 1 })
                    if actual == key));
        }
    }
}

#[test]
fn empty_allocates_nothing() {
    let empty = capacity::Count::EMPTY;
    let (fifo, fixed) = Tracker::assert_idle(|| {
        (
            slab::Slab::<usize, Tag>::try_from(empty),
            slab::Slab::<usize, Tag, { u32::MAX }, tagged::raw::Hook>::try_from(empty),
        )
    });
    assert_eq!(fifo.expect("fifo").available(), 0);
    assert_eq!(fixed.expect("no heads").available(), 0);
}

#[test]
fn empty_retains_heads() {
    use o3::depot::queue::group::capacity;

    let count = capacity::Count::<2>::try_from(0usize).expect("two heads");
    let ((), [allocs, bytes, frees, released]) = Tracker::measure(|| {
        let slab = slab::Slab::<usize, Tag, { u32::MAX }, tagged::raw::Hook, 2>::try_group(count)
            .expect("head storage");
        assert_eq!(slab.available(), 0);
        assert!(slab.front_pair(READY).is_none());
        assert!(slab.front_pair(WAITING).is_none());
    });
    assert_eq!((allocs, frees, released), (1, 1, bytes));
}

#[test]
fn edits_owned_slot() {
    let mut fifo = slab::Slab::<usize, Tag, 1>::try_from(capacity::Count::new(2)).expect("fifo");
    let [first, second] = [1, 2].map(|value| fifo.vacant().expect("slot").insert(value).key());
    Tracker::assert_idle(|| {
        let mut entry = fifo.try_entry(first).expect("first");
        let address = entry.as_ref() as *const usize;
        *entry.as_mut() = 3;
        assert_eq!(fifo.front_pair(), Some((first, &3)));
        let edited = fifo.try_entry(first).expect("edited");
        let read = edited.as_ref();
        assert_eq!(read as *const usize, address);
        assert_eq!(*read, 3);
        assert_eq!(fifo.available(), 0);
        assert_eq!(fifo.pop_front(), Some(3));
        assert_eq!(fifo.front_pair(), Some((second, &2)));
        assert_eq!(fifo.pop_front(), Some(2));
        assert!(
            matches!(fifo.try_entry(first), Err(slab::Error::Retired { key, .. }) if key == first)
        );
        assert_eq!(fifo.available(), 0);
    });
}

#[test]
fn recycles_after_remove() {
    let mut queue = (slab::Slab::<String, Domain>::try_from(capacity::Count::new(3)))
        .expect("the three-slot generational FIFO must allocate");
    let (canceled, vacant) = queue.vacant().expect("the first reservation fits").key();
    drop(vacant);
    let (first, vacant) = queue.vacant().expect("the canceled slot is reusable").key();
    assert!(vacant.insert(String::from("first")).key() == first);
    assert_eq!(first.index(), canceled.index());
    assert!(
        matches!(queue.try_entry(canceled), Err(slab::Error::Generation { key, actual })
        if key == canceled && actual == first.generation())
    );
    let [second, third] =
        ["second", "third"].map(|value| queue.vacant().expect("slot").insert(value.into()).key());

    assert_eq!(queue.available(), 0);
    assert!(queue.vacant().is_none());
    let (front, value) = queue.front_pair().expect("front");
    assert!(front == first);
    assert_eq!(value, "first");

    let mut entry = queue.entry(second).expect("second");
    entry.as_mut().push_str("-updated");
    assert_eq!(queue.entry(first).expect("first").remove(), "first");
    assert!(queue.entry(first).is_none());
    let vacant = queue.vacant().expect("reuse");
    let reused = vacant.insert(String::from("reused")).key();
    assert_eq!(reused.index(), first.index());
    assert_ne!(reused.generation(), first.generation());

    for (key, expected) in [
        (second, "second-updated"),
        (third, "third"),
        (reused, "reused"),
    ] {
        assert!(queue.front_pair().map(|(front, _)| front) == Some(key));
        assert_eq!(queue.pop_front().as_deref(), Some(expected));
    }
    assert!(queue.is_empty());
    assert_eq!(queue.available(), 3);
}

#[test]
fn matches_deque_model() {
    const CAPACITY: usize = 17;
    let mut queue = (slab::Slab::<u64, Domain>::try_from(capacity::Count::new(CAPACITY as u32)))
        .expect("the seventeen-slot model FIFO must allocate");
    let mut model = VecDeque::new();
    let mut rng = Lcg::<1_442_695_040_888_963_407>::new(0x9e37_79b9_7f4a_7c15u64);

    for step in 0..20_000u64 {
        let seed = rng.advance();
        match (seed >> 61) as u8 {
            0..=2 => {
                let value = seed ^ step.rotate_left(17);
                match queue.vacant() {
                    Some(vacant) => {
                        let slot = vacant.insert(value).key();
                        assert!(model.len() < CAPACITY);
                        assert!(!model.iter().any(|(current, _)| *current == slot));
                        model.push_back((slot, value));
                    }
                    None => {
                        assert_eq!(model.len(), CAPACITY);
                    }
                }
            }
            3 | 4 => {
                let head = queue.front_pair().map(|(key, _)| key);
                let actual = queue.pop_front();
                let expected = model.pop_front();
                assert!(head == expected.as_ref().map(|(key, _)| *key));
                assert_eq!(actual, expected.map(|(_, value)| value));
            }
            5 if !model.is_empty() => {
                let pos = seed as usize % model.len();
                let (slot, value) = model.remove(pos).expect("the model position exists");
                assert_eq!(
                    queue
                        .entry(slot)
                        .expect("the modeled generational slot is occupied")
                        .remove(),
                    value
                );
                assert!(queue.entry(slot).is_none());
            }
            6 if !model.is_empty() => {
                let pos = seed as usize % model.len();
                let (slot, value) = &mut model[pos];
                *value = value.rotate_left(7);
                *queue
                    .entry(*slot)
                    .expect("the modeled generational slot is occupied")
                    .as_mut() = *value;
            }
            _ => {
                let actual = queue.front_pair();
                assert!(actual == model.front().map(|(key, value)| (*key, value)));
            }
        }
        assert_eq!(queue.is_empty(), model.is_empty());
        assert_eq!(queue.available(), CAPACITY - model.len());
    }

    while let Some((key, value)) = model.pop_front() {
        assert!(queue.front_pair().map(|(head, _)| head) == Some(key));
        assert_eq!(queue.pop_front(), Some(value));
    }
    assert!(queue.is_empty());
}
