pub mod common;

use std::{cell::Cell, num::NonZero};

use common::{Counted, alloc::system::Tracker};
use o3::depot::{
    arena::slab::Store,
    capacity::Count,
    queue::{indexed::fifo, pool},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn seeded_fifo_keeps_owner() {
    let drops = Cell::new(Some(0));
    let rejected = Tracker::fail_after(0, || {
        fifo::List::try_with(NonZero::<u32>::MIN, (7, Counted(&drops)))
    });
    assert!(matches!(rejected, Err(o3::alloc::Error::Exhausted)));
    assert_eq!(drops.get(), Some(1));
    let mut queue =
        fifo::List::try_with(NonZero::<u32>::MIN, (11, Counted(&drops))).expect("one seeded slot");
    assert_eq!(
        (queue.capacity(), queue.len(), drops.get()),
        (1, 1, Some(1))
    );
    assert!(matches!(queue.entry(0), Some(fifo::Entry::Occupied(entry)) if entry.get().0 == 11));
    drop(queue);
    assert_eq!(drops.get(), Some(2));
}

#[test]
fn drops_fifo_values_once() {
    let drops = [Cell::new(Some(0)), Cell::new(Some(0))];
    {
        let mut queue = fifo::List::try_new(2).expect("two indexed slots");
        for (index, drops) in drops.iter().enumerate() {
            queue
                .vacant_entry(index as u32)
                .expect("vacant slot")
                .push_back(Counted(drops));
        }
    }
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 2]);
}

#[test]
fn drops_pool_values_once() {
    let drops = [Cell::new(Some(0)), Cell::new(Some(0))];
    {
        let plan = pool::Plan::new(2, 1).expect("one two-slot lane");
        let mut arena = pool::Lanes::<_, ()>::try_new(plan).expect("lane allocation");
        let mut lane = arena.get_mut(0).expect("configured lane");
        for drops in &drops {
            lane.push_back(Counted(drops)).expect("available slot");
        }
    }
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 2]);
}

#[test]
fn clear_restores_slab() {
    let drops = [const { Cell::new(Some(0)) }; 4];
    {
        let mut slab = Store::<Counted<_>>::try_new(Count::new(2)).expect("two clearable slots");
        for drops in &drops[..2] {
            slab.insert(Counted(drops)).expect("available slot");
        }
        slab.clear();
        assert_eq!(slab.len(), Count::EMPTY);
        assert!(!slab.is_full());
        assert_eq!(drops.each_ref().map(Cell::get), [1, 1, 0, 0].map(Some));
        for drops in &drops[2..] {
            slab.insert(Counted(drops)).expect("cleared slot");
        }
        assert_eq!(drops.each_ref().map(Cell::get), [1, 1, 0, 0].map(Some));
    }
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 4]);
}
