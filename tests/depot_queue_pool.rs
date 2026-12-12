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
        queue::pool,
        raw::Proof,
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
        assert_eq!(*value, 20);
        index
    };
    assert_eq!(lane.pop_front(), Some(10));
    lane.vacant().expect("free node").append(40);
    // SAFETY: the selected node survives in this exact lane; its fresh borrow retains the suffix.
    let proof =
        unsafe { Proof::<_, index::Initialized<()>>::new((pool::View::from(&lane), index)) };
    assert!(proof.into().copied().eq([20, 30, 40]));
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
    let plan = pool::Plan::new(4, 2).expect("four slots and two lanes");
    let mut queues = pool::Lanes::<_>::try_new(plan).expect("queue allocation");
    {
        let count = capacity::Count::new(3);
        queues.check(count).expect("first flight fits");
        let first = queues.try_bind_mut(0).expect("first lane");
        // SAFETY: neither lane has consumed any of the three admitted slots.
        let reserved = unsafe { first.reserve(count) };
        drop(reserved);
        assert_eq!(queues.available(), 4);
        let mut initial = array::Vec::from([10, 11, 12]).into_iter();
        queues
            .try_bind_mut(0)
            .expect("first lane")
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
        let mut first = queues.try_bind_mut(0).expect("first lane");
        assert_eq!([first.pop_front(), first.pop_front()], [Some(11), Some(12)]);
        assert!(first.is_empty());
        let mut second = queues.try_bind_mut(1).expect("second lane");
        assert_eq!(
            [second.pop_front(), second.pop_front()],
            [Some(20), Some(21)]
        );
        assert!(second.is_empty());
    }
    assert_eq!(queues.available(), 4);
}

#[test]
fn orders_limit() {
    assert!(matches!(
        pool::Plan::new(usize::MAX, usize::MAX),
        Err(pool::Error::Slots {
            requested: usize::MAX
        })
    ));
    assert!(matches!(
        pool::Plan::new(0, usize::MAX),
        Err(pool::Error::Lanes {
            requested: usize::MAX
        })
    ));
    let count = u32::MAX as usize;
    let plan = pool::Plan::new(count, count).expect("full domains");
    assert_eq!((plan.slots(), plan.lanes()), (count, count));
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
        let removed = lane.front_entry().expect("initialized front").remove();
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
    lanes
        .try_bind_mut(1)
        .expect("last lane")
        .vacant()
        .expect("free node")
        .append(7);
    for index in [2, usize::MAX] {
        assert!(lanes.get(index).is_none());
        let error = lanes
            .try_bind_mut(index)
            .err()
            .expect("outside lane domain");
        assert_eq!(error, pool::Missing { index, lanes: 2 });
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
        lane.vacant().expect("free node").append(3);
        for value in [5, 7] {
            lane.vacant().expect("free node").append(value);
        }
        assert!(lane.vacant().is_none());
        *lane.borrow_mut().into_state() += 1;
        let mut front = lane.borrow_mut().front_entry().expect("nonempty lane");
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
    assert_eq!(
        [0, 1].map(|lane| lanes
            .try_bind_mut(lane)
            .expect("allocated lane")
            .pop_front()),
        [Some(0), Some(1)]
    );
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
    let front = pool::Front::from_source(unsafe { Proof::new((lane.borrow_mut(), head)) });
    drop(front.remove());
    assert_eq!(lane.pop_front(), Some(3));
    assert_eq!(lane.pop_front(), Some(5));
    assert!(lane.is_empty());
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

    let (value, lane) = lane.front_entry().expect("first head").take();
    assert_eq!(value, "head-mutated");
    assert_eq!(lane.count().get(), 1);
    assert_eq!(lane.front_entry().expect("second head").pop(), "tail");
    assert!(pool.get(0).expect("lane zero").is_empty());
    let other = pool.get(1).expect("neighboring lane");
    assert_eq!(other.len(), 1);
    assert_eq!(other.front().map(String::as_str), Some("other"));
}

#[test]
fn restore_or_discard_front() {
    let plan =
        (pool::Plan::new(2, 1)).expect("two slots and one lane must fit their index domains");
    let mut pool =
        (pool::Lanes::<String>::try_new(plan)).expect("the two-slot lane pool must allocate");
    let mut lane = (pool.try_bind_mut(0)).expect("the plan contains lane zero");
    lane.vacant()
        .expect("free node")
        .append(String::from("first"));
    lane.vacant()
        .expect("free node")
        .append(String::from("second"));

    {
        let removed = lane
            .front_entry()
            .expect("the full lane exposes its first value")
            .remove();
        assert_eq!(removed.item(), "first");
    }
    let lane = (pool.try_bind_mut(0)).expect("the plan contains lane zero");
    assert_eq!(
        pool::View::from(&lane).front().map(String::as_str),
        Some("first")
    );

    let removed = lane
        .front_entry()
        .expect("discard rollback leaves the first value at the front")
        .remove();
    let (vacant, value) = removed.into_parts();
    vacant.return_item(value + "-restored");
    let lane = (pool.try_bind_mut(0)).expect("the plan contains lane zero");
    assert_eq!(
        pool::View::from(&lane).front().map(String::as_str),
        Some("first-restored")
    );

    {
        let removed = lane
            .front_entry()
            .expect("restoration leaves the restored value at the front")
            .remove();
        let removed = removed.into_parts();
        assert_eq!(removed.1, "first-restored");
    }
    let lane = (pool.try_bind_mut(0)).expect("the plan contains lane zero");
    assert_eq!(
        pool::View::from(&lane).front().map(String::as_str),
        Some("second")
    );
}

#[test]
fn zero_lanes_are_inert() {
    let plan =
        (pool::Plan::new(0, 0)).expect("zero slots and zero lanes must fit their index domains");
    let mut pool = (pool::Lanes::<u8>::try_new(plan)).expect("the empty lane pool must allocate");

    assert_eq!(pool.available(), 0);
    assert_eq!(
        pool.try_bind_mut(0).err(),
        Some(pool::Missing { index: 0, lanes: 0 })
    );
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
        {
            let mut second = pool::Fifo::new(&arena);
            {
                let mut first = pool::Fifo::new(&arena);
                first
                    .vacant()
                    .expect("planned FIFO vacancy")
                    .push_back([1, 0, 0]);
                first
                    .vacant()
                    .expect("planned FIFO vacancy")
                    .push_back([2, 0, 0]);
                second
                    .vacant()
                    .expect("planned FIFO vacancy")
                    .push_back([3, 0, 0]);
                assert_eq!(arena.available(), 1);
                let mut values = first.iter();
                assert_eq!(values.next(), Some(&[1, 0, 0]));
                assert_eq!(values.next(), Some(&[2, 0, 0]));
                assert!(values.next().is_none());
            }
            assert_eq!(arena.available(), 3);
        }

        let free = CAPACITY;
        {
            let mut reserved = pool::Fifo::new(&arena);
            {
                let entry = reserved.vacant();
                assert!(entry.is_some(), "one vacant node");
                assert_eq!(arena.available(), free - 1);
            }
            assert_eq!(arena.available(), free);

            reserved
                .vacant()
                .expect("planned FIFO vacancy")
                .push_back([11, 0, 0]);
            assert_eq!(reserved.iter().next(), Some(&[11, 0, 0]));
            assert_eq!(arena.available(), free - 1);
        }
        assert_eq!(arena.available(), free);

        let mut reused = pool::Fifo::new(&arena);
        for value in 0..free {
            reused
                .vacant()
                .expect("returned slot")
                .push_back([value, 0, 0]);
        }
        assert!(reused.vacant().is_none());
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
        let mut front = (first.front_entry()).expect("the returned value must occupy the front");
        assert_eq!(front.get_mut()[0], 0);
        front.get_mut()[0] = 4;
        let (value, first) = front.take();
        assert_eq!(value, [4, 0, 0]);
        let front = (first.front_entry()).expect("the original lane must retain the second value");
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
            linked::raw::Live::append_ends(unsafe { Proof::new((node, &mut ends)) });
        }
        let front =
            hint::black_box(unsafe { arena.fifo_front(&mut ends) }).expect("nonempty queue");
        let address = ptr::from_ref(front.get());
        let retained = front.detach();
        assert_eq!(arena.available(), 0);
        let rest = unsafe { arena.fifo_front(&mut ends) }
            .expect("remaining node")
            .detach();
        drop(rest.into_inner());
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
    let drops = [cell::Cell::new(Some(0)), cell::Cell::new(Some(0))];
    {
        let arena = depot::raw::Arena::<Tracked<'_>>::try_new(2usize).expect("two nodes");
        {
            let mut queue = pool::Fifo::new(&arena);
            for index in 0..2 {
                queue
                    .vacant()
                    .expect("unused slot")
                    .push_back(Tracked::try_new(index, &drops).expect("drop counter exists"));
            }
            drop(queue.pop_front().expect("nonempty queue"));
            assert_eq!(drops[0].get(), Some(1));
            mem::forget(queue);
        }
    }
    assert_eq!(drops.each_ref().map(cell::Cell::get), [Some(1); 2]);
}
