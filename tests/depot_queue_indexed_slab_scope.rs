pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use common::{
    alloc::system::Tracker,
    depot::{
        index::capacity::Count,
        queue::indexed::slab::{Domain, READY, WAITING},
    },
};
use o3::depot::{
    capacity,
    queue::{indexed::slab, tagged},
};

#[test]
fn restores_last_generation() {
    let mut queue = slab::Slab::<usize, (), 1, tagged::raw::Hook, 2, _>::try_from(Count::<3>::FULL)
        .expect("three queue slots must allocate");
    let slot = queue
        .vacant()
        .expect("the empty queue has a slot")
        .select(READY);
    let key = slot.insert(7).key();
    for value in 8..12 {
        let entry =
            (queue.try_entry(key)).expect("queue handle must retain its original generation");

        let (previous, pending) = entry.take(READY);
        assert_eq!(previous + 1, value);
        Tracker::assert_idle(|| pending.restore(value));
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.available(), 2);
        assert!((queue.front_pair(READY)) == (Some((key, &value))));
    }
    {
        let entry =
            (queue.try_entry(key)).expect("queue handle must retain its original generation");
        let taken = entry.take(READY);
        assert_eq!(taken.0, 11);
    }
    assert_eq!(queue.len(), 0);
    assert_eq!(queue.available(), 2);
    assert!(matches!(queue.try_entry(key),
        Err(slab::Error::Retired { key: actual, .. }) if actual == key));
}

#[test]
fn retires_extracted_slot() {
    let mut queue = slab::Slab::<usize, (), 3, tagged::raw::Hook, 2, _>::try_from(Count::<3>::FULL)
        .expect("three queue slots must allocate");
    let slot = queue
        .vacant()
        .expect("the empty queue has a slot")
        .select(READY);
    let entry = slot.insert(1);
    let key = entry.key();
    {
        let taken = entry.take(READY);
        assert_eq!(taken.0, 1);
    }
    assert_eq!(queue.available(), 3);
    let slot = queue
        .vacant()
        .expect("the abandoned extraction returns its slot")
        .select(WAITING);
    let current = slot.insert(2).key();
    assert_eq!(current.index(), key.index());
    assert!((Some(current.generation())) == (key.generation().checked_add(1)));
    assert!(matches!(queue.try_entry(key),
        Err(slab::Error::Generation { actual, .. }) if actual == current.generation()));
}

#[test]
fn selects_ordered_policy() {
    let mut queue = slab::Slab::<usize, (), 3, tagged::raw::Hook, 2, _>::try_from(Count::<3>::FULL)
        .expect("three queue slots must allocate");
    let slot = queue
        .vacant()
        .expect("the empty queue has a slot")
        .select(WAITING);
    let waiting = slot.insert(20).key();
    let order = [
        (READY, String::from("ready")),
        (WAITING, String::from("waiting")),
    ];
    {
        let (selected, counts) = Tracker::measure(|| queue.select(order));
        assert_eq!(counts[0], 0);
        let (policy, entry) = (selected).expect("the second lane contains a value");
        assert_eq!(policy, "waiting");
        assert!((entry.key()) == (waiting));
    }
    let slot = queue
        .vacant()
        .expect("the first lane has space")
        .select(READY);
    let ready = slot.insert(10).key();
    let (policy, entry) =
        (queue.select([(READY, 1), (WAITING, 2)])).expect("both lanes contain a value");
    assert_eq!(policy, 1);
    assert!((entry.key()) == (ready));
    assert_eq!(entry.remove(), 10);
    let (policy, entry) =
        (queue.select([(READY, 1), (WAITING, 2)])).expect("the second lane remains occupied");
    assert_eq!(policy, 2);
    assert_eq!(entry.remove(), 20);
    assert!(queue.select([(READY, 1), (WAITING, 2)]).is_none());
}

#[test]
fn owned_alloc_is_exact() {
    use o3::depot::queue::indexed::slab;

    const CAPACITY: usize = 257;
    const ALLOCATION_BYTES: usize = 5_160;

    let (queue, alloc) = Tracker::measure(|| {
        slab::Slab::<u64, Domain>::try_from(capacity::Count::new(CAPACITY as u32))
    });
    assert_eq!(alloc, [1, ALLOCATION_BYTES, 0, 0]);
    let mut queue = (queue).expect("the owned FIFO must allocate");

    Tracker::assert_idle(|| {
        let mut slots = [None; 257];
        for (index, slot) in slots.iter_mut().enumerate() {
            let vacant = (queue.vacant()).expect("each modeled index has a vacancy");
            *slot = Some(vacant.insert(index as u64).key());
        }
        for (index, slot) in slots.into_iter().enumerate() {
            let slot = slot.expect("occupied slot");
            assert_eq!(
                queue.entry(slot).map(|entry| *entry.as_ref()),
                Some(index as u64)
            );
            if index & 1 == 0 {
                assert_eq!(
                    queue.entry(slot).expect("occupied owned slot").remove(),
                    index as u64
                );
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
