pub mod common;

use std::{cell::Cell, num::NonZero};

use common::{Counted, alloc::system::Tracker, depot::queue::indexed::slab::layout::Aligned};
use o3::depot::{
    capacity, map,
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
            let Some(map::Entry::Vacant(slot)) = queue.entry(index as u32) else {
                panic!("vacant slot")
            };
            slot.push_back(Counted(drops));
        }
    }
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 2]);
}

#[test]
fn drops_planes() {
    let drops = [Cell::new(Some(0)), Cell::new(Some(0))];
    let store = fifo::raw::Store::<_, (), 2>::try_count(capacity::Count::new(1)).expect("row");
    let row = store.get(0).expect("first row");
    let member = unsafe {
        row.write_back::<0, false>(Counted(&drops[0]));
        row.write_back::<1, false>(Counted(&drops[1]));
        row.classify::<0>()
    };
    let map::Entry::Occupied(plane) = member else {
        panic!("linked plane")
    };
    let (_, value) = plane.remove();
    assert_eq!(drops.each_ref().map(Cell::get), [Some(0); 2]);
    drop(store);
    assert_eq!(drops.each_ref().map(Cell::get), [Some(0), Some(1)]);
    drop(value);
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 2]);
}

#[test]
fn drops_pool_values_once() {
    let tail = Cell::new(Some(0usize));
    let drops = [Cell::new(Some(0)), Cell::new(Some(0))];
    {
        let plan = pool::Plan::new(2, 2).expect("two slots and lanes");
        let mut arena =
            pool::Lanes::<_, Option<Aligned<'_>>>::try_new(plan).expect("lane allocation");
        let mut lane = arena.try_bind_mut(0).expect("configured lane");
        for drops in &drops {
            lane.vacant()
                .expect("available slot")
                .append(Counted(drops));
        }
        *arena.try_bind_mut(1).expect("last lane").into_state() = Some(Aligned(Counted(&tail)));
    }
    assert_eq!(tail.get(), Some(1));
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 2]);
}
