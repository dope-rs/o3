pub mod common;

use std::{alloc::Layout, cell, hint, mem, pin::Pin, ptr, rc::Rc};

use common::{
    alloc::system::Tracker,
    depot::{
        arena::{linked::RoomAtDrop, pool::Pinned},
        model::drops::{Aligned, Tracked},
    },
};
use o3::{
    depot::{
        self,
        arena::linked::{self, fifo, fifo::ends, raw::Node},
        array, capacity, index,
        queue::pool::{self, Front},
        raw::{Project, Proof},
    },
    mem::Return as _,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn resumes_surviving_suffix() {
    let mut lanes = pool::Lanes::<u32>::try_new(pool::Plan::new(3, 1).expect("one lane"))
        .expect("node storage");
    let mut lane = hint::black_box(lanes.try_bind_mut(0).expect("allocated lane"));
    for value in [10, 20, 30] {
        lane.vacant().expect("free node").append(value);
    }
    let index = {
        let mut iter = pool::View::from(&lane).iter();
        let _ = iter.next();
        let (index, value) = iter.next_entry().expect("second node");
        assert_eq!(iter.next(), Some(&30));
        assert!(iter.next_entry().is_none());
        assert!(iter.next().is_none());
        assert_eq!(*value, 20);
        index
    };
    assert_eq!(lane.pop_front(), Some(10));
    lane.vacant().expect("free node").append(40);
    // SAFETY: the selected node survives in this exact lane; its fresh borrow retains the suffix.
    let proof = unsafe {
        Proof::<_, index::Initialized<()>>::initialized((pool::View::from(&lane), index))
    };
    assert!(Project::project(proof).copied().eq([20, 30, 40]));
}

#[test]
fn move_keeps_address() {
    let plan = pool::Plan::new(1, 1).expect("one lane and slot");
    let mut lanes = pool::Lanes::<Pinned>::try_new(plan).expect("one resident allocation");
    lanes
        .try_bind_mut(0)
        .expect("lane zero")
        .vacant()
        .expect("free node")
        .append(Pinned::default());
    let address = {
        let resident = lanes
            .get(0)
            .expect("lane zero")
            .front()
            .expect("resident front");
        resident.value.set(7);
        ptr::from_ref(resident)
    };
    let mut moved = Some(lanes);
    let lanes = Pin::new(&mut moved)
        .get_mut()
        .as_mut()
        .expect("moved owner");
    let resident = lanes
        .get(0)
        .expect("lane zero")
        .front()
        .expect("same resident");
    assert_eq!(ptr::from_ref(resident), address);
    assert_eq!(resident.value.get(), 7);
    let resident = lanes
        .try_bind_mut(0)
        .expect("lane zero")
        .pop_front()
        .expect("movable resident");
    assert_eq!(resident.value.get(), 7);
}

#[test]
fn admission_is_atomic() {
    for (slots, lanes, count) in [(1, 1, 1), (4, 2, 3)] {
        let plan = pool::Plan::new(slots, lanes).expect("lane plan");
        let mut queues = pool::Lanes::<_>::try_new(plan).expect("queue allocation");
        let count = capacity::Count::new(count);
        assert_eq!(queues.available(), slots);
        queues.check(count).expect("first flight fits");
        let first = queues.try_bind_mut(0).expect("first lane");
        let reserved = first.try_reserve(count).expect("first flight fits");
        drop(reserved);
        assert_eq!(queues.available(), slots);
        let first = queues.try_bind_mut(0).expect("first lane");
        if slots == 1 {
            assert!(first.try_reserve(count).is_ok());
            continue;
        }
        let mut initial = array::Vec::from([10, 11, 12]).into_iter();
        first
            .try_extend(&mut initial)
            .expect("cancellation refunded the first flight");
        let mut input = array::Vec::from([20, 21]).into_iter();
        assert!(matches!(
            queues.try_bind_mut(1).expect("second lane").try_extend(&mut input),
            Err(cause) if cause.requested.get() == 2 && cause.available == 1
        ));
        assert_eq!(input.len(), 2);
        let mut first = queues.try_bind_mut(0).expect("first lane");
        assert_eq!(first.pop_front(), Some(10));
        queues
            .try_bind_mut(1)
            .expect("second lane")
            .try_extend(&mut input)
            .expect("released slot admits the flight");
        for (index, values) in [(0, [11, 12]), (1, [20, 21])] {
            let mut lane = queues.try_bind_mut(index).expect("admitted lane");
            assert_eq!([lane.pop_front(), lane.pop_front()], values.map(Some));
            assert!(lane.is_empty());
        }
        assert_eq!(queues.available(), 4);
    }
}

#[test]
fn orders_limit() {
    let max = usize::MAX;
    for (slots, error) in [
        (max, pool::Error::Slots { requested: max }),
        (0, pool::Error::Lanes { requested: max }),
    ] {
        assert_eq!(pool::Plan::new(slots, max), Err(error));
    }
    let count = u32::MAX as usize;
    let plan = pool::Plan::new(count, count).expect("full domains");
    assert_eq!((plan.slots(), plan.lanes()), (count, count));
    assert!(matches!(
        Tracker::fail_after(0, || pool::Lanes::<()>::try_new(plan)),
        Err(o3::alloc::Error::Overflow)
    ));
    if usize::BITS > u32::BITS {
        let plan = pool::Plan::new(0, count).expect("full lane domain");
        let result = Tracker::fail_after(0, || pool::Lanes::<()>::try_new(plan));
        assert!(matches!(result, Err(o3::alloc::Error::Exhausted)));
    }
}

#[test]
fn skips_forgotten_removal() {
    let drops = [cell::Cell::new(Some(0))];
    let plan = (pool::Plan::new(2, 1)).expect("two slots and one lane must fit");
    {
        let mut lanes =
            (pool::Lanes::<Tracked<'_>>::try_new(plan)).expect("the lane must allocate");
        let mut lane = lanes.try_bind_mut(0).expect("allocated lane");
        lane.vacant()
            .expect("free node")
            .append(Tracked::try_new(0, &drops).expect("drop counter exists"));
        let removed = Front::new(lane).expect("initialized front").remove();
        let (vacant, value) = removed.into_parts();
        drop(value);
        assert_eq!(drops[0].get(), Some(1));
        mem::forget(vacant);
    }
    assert_eq!(drops[0].get(), Some(1));
}

#[test]
fn rejects_missing_lanes() {
    let plan = pool::Plan::new(3, 2).expect("two lanes");
    let mut lanes = pool::Lanes::<u64>::try_new(plan).expect("allocated lanes");
    let mut last = lanes.try_bind_mut(1).expect("last lane");
    last.vacant().expect("free node").append(7);
    for index in [2, usize::MAX] {
        assert!(lanes.get(index).is_none());
        let error = depot::Bounds { index, capacity: 2 };
        assert_eq!(lanes.try_bind_mut(index).err(), Some(error));
    }
    assert_eq!(lanes.available(), 2);
    assert!(lanes.get(0).expect("first lane").is_empty());
    assert_eq!(lanes.get(1).expect("last lane").front(), Some(&7));
}

#[test]
fn reuses_bound_lane() {
    let plan = pool::Plan::new(3, 2).expect("two lanes");
    let mut lanes = pool::Lanes::<u64, u64>::try_new(plan).expect("allocated lanes");
    Tracker::assert_idle(|| {
        let mut lane = lanes.try_bind_mut(1).expect("last lane");
        *lane.borrow_mut().into_state() = 10;
        for value in [3, 5, 7] {
            lane.vacant().expect("free node").append(value);
        }
        assert!(lane.vacant().is_none());
        *lane.borrow_mut().into_state() += 1;
        let mut front = lane.front_mut().expect("nonempty lane");
        let (value, state) = front.parts_mut();
        *value += *state;
        *state += 2;
        assert_eq!(front.pop(), 14);
        assert_eq!(lane.pop_front(), Some(5));
        assert_eq!(lane.pop_front(), Some(7));
        assert!(lane.front_mut().is_none());
        assert_eq!(*pool::View::from(&lane).state(), 13);
        let state = pool::View::from(lane).state();
        assert_eq!(*state, 13);
    });
    assert_eq!(lanes.available(), 3);
    assert_eq!(*lanes.get(0).expect("first lane").state(), 0);
}

#[test]
fn borrowed_lane_indices() {
    let plan = pool::Plan::new(2, 2).expect("two lanes");
    let mut lanes =
        pool::Lanes::<usize, cell::Cell<usize>>::try_new(plan).expect("allocated lanes");
    for index in 0..lanes.len() {
        let mut lane = lanes.try_bind_mut(index).expect("allocated lane");
        pool::View::from(&lane).state().set(index);
        let index = pool::View::from(&lane).state().get();
        lane.vacant().expect("free node").append(index);
    }
    for index in [0, 1] {
        let mut lane = lanes.try_bind_mut(index).expect("allocated lane");
        assert_eq!(lane.pop_front(), Some(index));
    }
}

#[test]
fn bound_lane() {
    let plan = pool::Plan::new(1, 2).expect("two lanes");
    let mut lanes = pool::Lanes::<u64, u64>::try_new(plan).expect("allocated lanes");
    let last = 1usize;
    let live = unsafe { Proof::<_, index::Initialized<()>>::initialized((&mut lanes, last)) };
    let mut lane = Project::project(live);
    *lane.borrow_mut().into_state() = 10;
    lane.vacant().expect("free node").append(3);
    let live = unsafe { Proof::<_, index::Initialized<()>>::initialized((&lanes, last)) };
    let view = Project::project(live);
    assert_eq!((*view.state(), view.front()), (10, Some(&3)));
    assert!(lanes.get(0).expect("first lane").is_empty());
}

#[test]
fn retains_head_transition() {
    let plan = pool::Plan::new(2, 1).expect("one lane");
    let mut lanes = pool::Lanes::<u64>::try_new(plan).expect("lane allocation");
    let mut lane = lanes.try_bind_mut(0).expect("only lane");
    lane.vacant().expect("free node").append(3);
    lane.vacant().expect("free node").append(5);
    let (head, _) = pool::View::from(&lane)
        .iter()
        .next_entry()
        .expect("nonempty lane");
    // SAFETY: this exact lane and its current head remain borrowed and unchanged.
    let front = Front::from_source(unsafe { Proof::initialized((lane.borrow_mut(), head)) });
    drop(front.remove());
    let front = lane.front_mut().expect("restored head");
    assert_eq!(*front.get(), 3);
    assert_eq!(lane.pop_front(), Some(3));
    assert_eq!(lane.pop_front(), Some(5));
    assert!(lane.is_empty());
}

#[test]
fn withdraws_single_front() {
    let drops = [const { cell::Cell::new(Some(0)) }; 3];
    let plan = pool::Plan::new(2, 2).expect("two slots and lanes");
    let mut lanes = pool::Lanes::<Tracked<'_>>::try_new(plan).expect("lane storage");
    let lane = lanes.try_bind_mut(0).expect("first lane");
    let mut lane = lane.into_single().err().expect("empty lane");
    assert!(lane.is_empty());
    for index in 0..2 {
        lane.vacant()
            .expect("free slot")
            .append(Tracked::try_new(index, &drops).expect("drop counter"));
    }
    let mut lane = lane.into_single().err().expect("two values");
    assert_eq!(lane.count().get(), 2);
    drop(lane.pop_front().expect("first value"));
    assert_eq!(drops[0].get(), Some(1));

    let Ok(front) = lane.into_single() else {
        panic!("one remaining value");
    };
    let address = ptr::from_ref(front.get());
    let mut payload = front.into_payload();
    assert_eq!(ptr::from_ref(payload.get_mut()), address);
    assert_eq!(drops[1].get(), Some(0));
    drop(payload);
    assert_eq!(drops[1].get(), Some(1));
    assert_eq!(lanes.available(), 2);
    assert!(lanes.get(0).expect("first lane").is_empty());

    let mut other = lanes.try_bind_mut(1).expect("second lane");
    let mut slot = other.vacant().expect("refunded slot");
    assert_eq!(slot.get_mut().as_ptr(), address);
    slot.append(Tracked::try_new(2, &drops).expect("drop counter"));
    mem::forget(other.front_mut().expect("reused front").into_payload());
    assert_eq!(lanes.available(), 2);
    drop(lanes);
    assert_eq!(
        drops.each_ref().map(cell::Cell::get),
        [Some(1), Some(1), Some(0)]
    );
}

#[test]
fn mutates_and_takes_front() {
    let plan = pool::Plan::new(3, 2).expect("three slots and two lanes");
    let mut pool = pool::Lanes::<String>::try_new(plan).expect("lane storage");
    pool.try_bind_mut(1)
        .expect("neighboring lane")
        .vacant()
        .expect("free node")
        .append(String::from("other"));
    let mut lane = pool.try_bind_mut(0).expect("lane zero");
    for value in ["head", "tail"] {
        lane.vacant()
            .expect("free node")
            .append(String::from(value));
    }
    let view = pool::View::from(&lane);
    let head = view.front().expect("borrowed head");
    assert_eq!(head, "head");
    assert_eq!(view.back().map(String::as_str), Some("tail"));
    let pointer = ptr::from_ref(head);

    let mut front = lane.front_mut().expect("mutable head");
    front.get_mut().push_str("-mutated");
    assert_eq!(ptr::from_ref(front.get()), pointer);
    let head = pool::View::from(&lane).front().expect("retained head");
    assert_eq!(head, "head-mutated");
    assert_eq!(ptr::from_ref(head), pointer);
    assert_eq!(lane.count().get(), 2);

    let (value, lane) = Front::new(lane).expect("first head").take();
    assert_eq!(value, "head-mutated");
    assert_eq!(lane.count().get(), 1);
    assert_eq!(Front::new(lane).expect("second head").pop(), "tail");
    assert!(pool.get(0).expect("lane zero").is_empty());
    let other = pool.get(1).expect("neighboring lane");
    assert_eq!(other.len(), 1);
    assert_eq!(other.front().map(String::as_str), Some("other"));
}

#[test]
fn restore_or_discard_front() {
    let plan = pool::Plan::new(2, 1).expect("two slots and one lane");
    let mut pool = pool::Lanes::<String>::try_new(plan).expect("lane storage");
    let mut lane = pool.try_bind_mut(0).expect("only lane");
    lane.vacant()
        .expect("free node")
        .append(String::from("first"));
    drop(
        lane.vacant()
            .expect("free node")
            .insert(String::from("cancel")),
    );
    assert_eq!(lane.count().get(), 1);
    lane.vacant()
        .expect("free node")
        .append(String::from("second"));

    let first = Front::new(lane).expect("full lane");
    assert_eq!(first.remove().item(), "first");

    let lane = pool.try_bind_mut(0).expect("only lane");
    let front = Front::new(lane).expect("rollback");
    assert_eq!(front.get(), "first");
    let (vacant, value) = front.remove().into_parts();
    vacant.return_item(value + "-restored");

    let lane = pool.try_bind_mut(0).expect("only lane");
    let front = Front::new(lane).expect("restored front");
    assert_eq!(front.get(), "first-restored");
    {
        let removed = front.remove().into_parts();
        assert_eq!(removed.1, "first-restored");
    }
    let lane = pool.get(0).expect("only lane");
    assert_eq!(lane.front().map(String::as_str), Some("second"));
}

#[test]
fn zero_lanes_are_inert() {
    let plan = pool::Plan::new(0, 0).expect("empty plan");
    let mut pool = pool::Lanes::<u8>::try_new(plan).expect("empty pool");
    assert_eq!(pool.available(), 0);
    let error = depot::Bounds {
        index: 0,
        capacity: 0,
    };
    assert_eq!(pool.try_bind_mut(0).err(), Some(error));
    assert!(pool.get(0).is_none());
}

#[test]
fn reports_layout() {
    for count in [0, 3] {
        let count = hint::black_box(count);
        let ((layout, _arena), activity) = Tracker::measure(|| {
            let layout =
                Layout::array::<Node<Aligned<'_>>>(count).expect("representable node layout");
            let arena = depot::raw::Arena::<Aligned<'_>>::try_new(count).expect("node allocation");
            (layout, arena)
        });
        assert_eq!(activity, [usize::from(count != 0), layout.size(), 0, 0]);
        assert_eq!(layout.align(), mem::align_of::<Aligned<'_>>());
    }
}

#[test]
fn fifos_share_nodes() {
    const CAPACITY: usize = 4;
    const BYTES: usize = CAPACITY * 32;

    let (result, build) = Tracker::measure(|| depot::raw::Arena::<[usize; 3]>::try_new(CAPACITY));
    let arena = result.expect("the four-node FIFO arena must allocate");
    assert_eq!(build, [1, BYTES, 0, 0]);

    Tracker::assert_idle(|| {
        let mut second = linked::raw::Partition::new(&arena);
        let mut first = linked::raw::Partition::new(&arena);
        for (queue, values) in [(&mut first, 1..3), (&mut second, 3..4)] {
            for value in values {
                queue.vacant().expect("free node").append([value, 0, 0]);
            }
        }
        assert_eq!(arena.available(), 1);
        assert!(first.iter().eq([&[1, 0, 0], &[2, 0, 0]]));
        drop(first);
        assert_eq!(arena.available(), 3);
        drop(second);

        let mut reserved = linked::raw::Partition::new(&arena);
        let entry = reserved.vacant().expect("one vacant node");
        assert_eq!(arena.available(), CAPACITY - 1);
        drop(entry);
        assert_eq!(arena.available(), CAPACITY);
        reserved.vacant().expect("free node").append([11, 0, 0]);
        assert_eq!(reserved.iter().next(), Some(&[11, 0, 0]));
        assert_eq!(arena.available(), CAPACITY - 1);
        drop(reserved);
        assert_eq!(arena.available(), CAPACITY);

        let mut reused = linked::raw::Partition::new(&arena);
        for value in 0..CAPACITY {
            reused.vacant().expect("free node").append([value, 0, 0]);
        }
        assert!(arena.vacant().is_none());
    });
}

#[test]
fn lanes_pack_states() {
    const CAPACITY: usize = 4;
    const LANES: usize = 2;
    const BYTES: usize = CAPACITY * 32 + LANES * mem::size_of::<fifo::Fifo>();

    let plan = (pool::Plan::new(CAPACITY, LANES))
        .expect("four node slots and two lanes must fit the u32 domain");
    let (result, build) = Tracker::measure(|| pool::Lanes::<[usize; 3]>::try_new(plan));
    let mut lanes = result.expect("the four-node two-lane arena must allocate");
    assert_eq!(build, [1, BYTES, 0, 0]);

    Tracker::assert_idle(|| {
        let mut first = (lanes.try_bind_mut(0)).expect("the first lane must exist");
        first.vacant().expect("free node").append([1, 0, 0]);
        let vacant = (first.vacant()).expect("the first lane has a spare slot");
        vacant.return_item([0, 0, 0]);
        let mut front = Front::new(first).expect("the returned value must occupy the front");
        assert_eq!(front.get_mut()[0], 0);
        front.get_mut()[0] = 4;
        let (value, first) = front.take();
        assert_eq!(value, [4, 0, 0]);
        let front = Front::new(first).expect("the original lane must retain the second value");
        assert_eq!(front.pop(), [1, 0, 0]);
    });

    let ((), teardown) = Tracker::measure(move || drop(lanes));
    assert_eq!(teardown, [0, 0, 1, BYTES]);
}

#[test]
fn retains_detached_front() {
    let room = [cell::Cell::new(None), cell::Cell::new(None)];
    let arena = Rc::new(depot::raw::Arena::try_new(2usize).expect("two nodes"));
    let (retained, address) = {
        let mut ends = ends::Exclusive::empty();
        for observed in &room {
            // SAFETY: these two iterations consume this arena's two admitted nodes.
            let node =
                unsafe { arena.reserve() }.insert(RoomAtDrop(Rc::downgrade(&arena), observed));
            linked::raw::Live::append_ends(unsafe { Proof::append(node, &mut ends) });
            assert_eq!(observed.get(), None);
        }
        let front = hint::black_box(depot::raw::Arena::fifo_front(unsafe {
            Proof::same(&*arena, &mut ends)
        }))
        .expect("nonempty queue");
        let address = ptr::from_ref(front.get());
        let retained = front.detach();
        assert_eq!(arena.available(), 0);
        let rest = depot::raw::Arena::fifo_front(unsafe { Proof::same(&*arena, &mut ends) })
            .expect("remaining node")
            .detach();
        let second = ptr::from_ref(rest.get());
        drop(rest.into_inner());
        let mut vacant = arena.vacant().expect("released slot");
        assert_eq!(vacant.get_mut().as_ptr(), second);
        drop(vacant);
        (retained, address)
    };
    assert_eq!(ptr::from_ref(retained.get()), address);
    assert_eq!(room.each_ref().map(cell::Cell::get), [None, Some(1)]);
    drop(retained);
    assert_eq!(room.each_ref().map(cell::Cell::get), [Some(1); 2]);
    assert_eq!(arena.available(), 2);
}

#[test]
fn forgotten_fifo_reclaimed() {
    let drops = [const { cell::Cell::new(Some(0)) }; 2];
    let arena = depot::raw::Arena::<Tracked<'_>>::try_new(2usize).expect("two nodes");
    let mut queue = linked::raw::Partition::new(&arena);
    for index in 0..2 {
        let slot = queue.vacant().expect("free node");
        slot.append(Tracked::try_new(index, &drops).expect("drop counter"));
    }
    drop(queue.pop_front().expect("nonempty queue"));
    assert_eq!(drops[0].get(), Some(1));
    mem::forget(queue);
    drop(arena);
    assert_eq!(drops.each_ref().map(cell::Cell::get), [Some(1); 2]);
}
