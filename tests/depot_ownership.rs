pub mod common;

use std::{cell::Cell, num::NonZero};

use common::{Counted, alloc::system::Tracker};
use o3::depot::{
    map,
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
    assert!(matches!(queue.entry(0), Some(map::Entry::Occupied(entry)) if entry.get().0 == 11));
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
        let mut lane = arena.try_bind_mut(0).expect("configured lane");
        for drops in &drops {
            lane.vacant()
                .expect("available slot")
                .append(Counted(drops));
        }
    }
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 2]);
}
