pub mod common;

use std::cell::Cell;

use common::{Counted, depot::queue::indexed::slab::layout::Aligned};
use o3::depot::{
    capacity, map,
    queue::{indexed::fifo, pool},
};

#[test]
fn drops_planes() {
    let drops = [const { Cell::new(Some(0)) }; 3];
    let store = fifo::raw::Store::<_, (), 2>::try_count(capacity::Count::new(2)).expect("rows");
    let row = store.get(0).expect("first row");
    let next = store.get(1).expect("second row");
    let member = unsafe {
        row.write_back::<0, false>(Counted(&drops[0]));
        row.write_back::<1, false>(Counted(&drops[1]));
        next.write_back::<1, false>(Counted(&drops[2]));
        row.classify::<0>()
    };
    let map::Entry::Occupied(plane) = member else {
        panic!("linked plane")
    };
    let (_, value) = plane.remove();
    assert_eq!(drops.each_ref().map(Cell::get), [Some(0); 3]);
    drop(store);
    assert_eq!(drops.each_ref().map(Cell::get), [Some(0), Some(1), Some(1)]);
    drop(value);
    assert_eq!(drops.each_ref().map(Cell::get), [Some(1); 3]);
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
