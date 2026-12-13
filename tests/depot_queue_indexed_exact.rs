pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use common::{alloc::system::Tracker, depot::model::Lcg};
use o3::depot::{map::Entry::Occupied, queue::indexed::fifo, raw::Project};

#[test]
fn rejects_bounds() {
    for capacity in [0, 1, 3] {
        let mut queue = fifo::List::<u64, u32>::try_new(capacity).expect("bounded queue");
        for index in [capacity as u32, u32::MAX] {
            let error = queue.try_entry(index).err().expect("out of bounds");
            assert_eq!((error.index, error.capacity), (index, capacity));
            assert!(queue.is_empty());
        }
    }
}

#[test]
fn compact_keys() {
    use o3::{alloc, base::num::bounded};

    type Queue = fifo::List<(), bounded::raw::U32<0, 1>>;
    assert!(matches!(Queue::try_new(3), Err(alloc::Error::Overflow)));

    let mut queue = Queue::try_new(2).expect("two physical identities");
    let key = bounded::raw::U32::exact::<1>();
    queue
        .try_entry(key)
        .expect("last slot")
        .schedule::<true>(());
    let (source, ()) = queue.pop().expect("queued slot");
    assert_eq!(*source.key(), key);
    assert_eq!(Project::project(source).index().raw(), 1);
}

#[test]
fn preserves_order() {
    let mut queue = fifo::List::<_, u32>::try_new(3).expect("slots");
    for i in 0..3 {
        queue.try_entry(i).expect("slot").schedule::<true>((i, 1));
    }
    let mut entry = queue.try_entry(0).expect("admission");
    entry.schedule::<true>((0, 1));
    entry.unlink((0, 2));
    assert_eq!(queue.len(), 3);
    assert!(matches!(queue.entry(0), Some(Occupied(row)) if *row.get() == (0, 1)));
    queue
        .try_entry(0)
        .expect("admission")
        .schedule::<true>((0, 2));
    assert_eq!(queue.pop_front(), Some((1, 1)));
    assert_eq!(queue.pop_front(), Some((2, 1)));
    assert_eq!(queue.len(), 1);
    assert!(matches!(queue.entry(0), Some(Occupied(row)) if *row.get() == (0, 2)));
    let mut entry = queue.try_entry(0).expect("admission");
    entry.unlink((0, 2));
    entry.unlink((0, 2));
    assert!(queue.is_empty());
}

#[test]
fn requeues_admitted_head() {
    use o3::depot::{self, index::Initialized};

    let mut rows = [1, 2, 3];
    let mut queue = fifo::List::<_, u32>::try_new(rows.len()).expect("slots");
    for i in 0..3 {
        queue.try_entry(i).expect("slot").schedule::<true>(i + 10);
    }
    queue.try_entry(0).expect("admission").schedule::<false>(10);
    let (source, value) = queue.pop().expect("queued head keeps its admission");
    let key = *source.key();
    assert_eq!((key, value), (1, 11));
    // SAFETY: this initialized slice has the queue's exact extent and is exclusively borrowed.
    let slot = unsafe {
        depot::raw::Proof::<_, Initialized<()>>::initialized((rows.as_mut_slice(), key as usize))
    };
    *Project::project(slot) = value;
    assert_eq!(rows, [1, 11, 3]);
    let mut entry = Project::project(source);
    assert_eq!(entry.index().raw(), 1);
    entry.schedule::<false>(value);
    entry.schedule::<false>(value);
    assert_eq!(queue.len(), 3);
    assert_eq!(queue.pop_front(), Some(12));
    assert_eq!(queue.pop_front(), Some(10));
    assert_eq!(queue.pop_front(), Some(11));
    assert!(queue.pop().is_none());
}

#[test]
fn matches_model() {
    use std::collections::VecDeque;

    let mut queue = fifo::List::<_, u32>::try_new(7).expect("seven physical identities");
    let mut model = VecDeque::new();
    let mut rng = Lcg::<1>::new(1_u64);
    for _ in 0..50_000 {
        let random = rng.advance();
        let index = (random >> 32) as u32 % 7;
        let value = (index, (random >> 48) as u8);
        match random % 4 {
            0 | 1 => {
                let mut entry = queue.try_entry(index).expect("physical identity");
                entry.schedule::<true>(value);
                entry.schedule::<true>(value);
                if !model.contains(&value) {
                    model.retain(|&(stored, _)| stored != index);
                    model.push_back(value);
                }
            }
            2 => {
                queue
                    .try_entry(index)
                    .expect("physical identity")
                    .unlink(value);
                model.retain(|stored| *stored != value);
            }
            _ => assert_eq!(queue.pop_front(), model.pop_front()),
        }
        if let Some(&(head, value)) = model.front() {
            assert!(
                matches!(queue.entry(head), Some(Occupied(row)) if *row.get() == (head, value))
            );
        }
        assert_eq!(queue.len(), model.len());
    }
    while let Some(value) = queue.pop_front() {
        assert_eq!(Some(value), model.pop_front());
    }
    assert!(model.is_empty());
}

#[test]
fn exact_allocates_once() {
    let (created, cold) = Tracker::measure(|| fifo::List::<u64, u32>::try_new(4));
    let freed = {
        let mut queue = created.expect("four exact slots");
        assert_eq!(cold, [1, 64, 0, 0]);
        Tracker::assert_idle(|| {
            let mut entry = queue.try_entry(2).expect("admitted slot");
            for value in 0..1_000 {
                entry.schedule::<true>(value);
                entry.schedule::<true>(value);
                entry.unlink(value + 1);
                entry.unlink(value);
            }
            entry.schedule::<true>(9);
            for _ in 0..1_000 {
                let (source, value) = queue.pop().expect("queued admission");
                let mut entry = Project::project(source);
                entry.schedule::<false>(value);
                entry.schedule::<false>(value);
            }
            assert_eq!(queue.pop_front(), Some(9));
            let error = queue.try_entry(4).err().expect("out of bounds");
            assert_eq!((error.index, error.capacity), (4, 4));
        });
        Tracker::begin()
    };
    freed.assert_freed(1, 64);
}
