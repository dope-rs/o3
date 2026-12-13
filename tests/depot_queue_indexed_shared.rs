pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{array, cell, collections::VecDeque, num::NonZero, ptr};

use common::{
    alloc::system::Tracker,
    depot::{
        map::{Query, Select},
        model::Lcg,
        queue::indexed::planes,
    },
};
use o3::depot::{
    Bounds, capacity,
    index::Initialized,
    map::{
        self,
        keyed::{
            self, Key, linked,
            pool::{Owner as _, Pool, fifo::Rows},
        },
    },
    queue::indexed::fifo,
    raw::{Project, Proof},
};

#[test]
fn rejects_bounds() {
    for capacity in [0, 1, 3] {
        let queue = fifo::raw::Store::<u64, (), 1, ()>::try_new(capacity).expect("queue");
        for index in [capacity, usize::MAX] {
            let error = queue.try_entry(index).err().expect("outside allocation");
            assert_eq!(error, Bounds { index, capacity });
        }
        assert!(queue.queue::<0>().next().is_none());
    }
}

#[test]
fn retains_slots() {
    let queue = fifo::raw::Store::<u64, cell::Cell<u64>, 1, ()>::try_new(7).expect("queue");
    let slots: [_; 7] = array::from_fn(|index| queue.try_entry(index).expect("slot"));
    let mut pending = VecDeque::new();
    let mut values = [None; 7];
    let mut rng = Lcg::<1>::new(41_u64);
    let lane = queue.queue::<0>();
    for step in 0..50_000 {
        let state = rng.advance();
        let op = state % 4;
        if op != 3 {
            let index = (state >> 32) as usize % slots.len();
            let slot = &slots[index];
            if values[index].is_some() {
                pending.retain(|&old| old != index);
            }
            if op == 2 {
                values[index] = None;
                slot.clear::<0>();
            } else {
                pending.push_back(index);
                values[index] = Some(step);
                slot.push::<0>(step);
                slot.state().set(step);
            }
        } else if let Some(index) = pending.pop_front() {
            let (observed, state, value) = lane.pop_front().expect("pending value");
            assert_eq!(observed, index);
            assert_eq!(Some(value), values[index].take());
            assert_eq!(state.get(), value);
            assert!(slots[index].get::<0>().is_none());
        } else {
            assert!(lane.next().is_none());
        }
        for (slot, &expected) in slots.iter().zip(&values) {
            assert_eq!(slot.get::<0>(), expected);
        }
    }
}

#[test]
fn retains_snapshots() {
    let queue = fifo::raw::Store::<u64, cell::Cell<u64>, 1, ()>::try_new(1).expect("queue");
    let first = queue.try_entry(0).expect("first borrow");
    // SAFETY: first retains this initialized physical slot in the same queue.
    let live = unsafe { Proof::<_, Initialized<()>>::initialized((&queue, first.index())) };
    let second = Project::project(live);
    first.push::<0>(11);
    let snapshot = second.get::<0>().expect("snapshot");
    first.clear::<0>();
    second.push::<0>(22);
    assert_eq!(snapshot, 11);
    assert_eq!(first.get::<0>(), Some(22));
    let state = first.state();
    state.set(33);
    let (slot, value) = queue.queue::<0>().next().expect("replacement");
    assert_eq!((value, slot.state().get()), (22, 33));
}

#[test]
fn counted_next() {
    let store = fifo::raw::Store::<(), (), 2>::try_count(capacity::Count::new(2)).expect("rows");
    for row in store.iter() {
        unsafe {
            row.write_back::<0, false>(());
            row.write_back::<1, false>(());
        }
    }
    let active = store.queue::<0>();
    let other = store.queue::<1>();
    for index in 0..2 {
        let (row, ()) = other.next().expect("linked");
        assert_eq!(row.position().get(), index);
        assert!(!row.is_linked::<1>());
        assert!(row.is_linked::<0>());
        assert_eq!(active.head().expect("active").position().get(), 0);
    }
    assert!(other.next().is_none());
}

#[test]
fn keeps_planes_independent() {
    let queue =
        fifo::raw::Store::<u64, cell::Cell<u64>, 2, ()>::try_new(3).expect("resident queues");
    let first = queue.try_entry(0).expect("first");
    let second = queue.try_entry(1).expect("second");
    let last = queue.try_entry(2).expect("last");
    let idle = queue.queue::<0>();
    let deferred = queue.queue::<1>();
    for epoch in 0..1_000 {
        first.push::<0>(epoch);
        second.push::<0>(epoch + 1);
        last.push::<0>(epoch + 2);
        last.push::<1>(epoch + 3);
        first.push::<1>(epoch + 4);
        second.push::<1>(epoch + 5);
        first.clear::<0>();
        last.push::<1>(epoch + 6);
        assert_eq!(first.get::<1>(), Some(epoch + 4));
        let (slot, value) = idle.next().expect("idle second");
        assert_eq!((slot.index(), value), (1, epoch + 1));
        slot.state().set(epoch);
        for (index, offset) in [(0, 4), (1, 5)] {
            let (slot, value) = deferred.next().expect("deferred");
            assert_eq!((slot.index(), value), (index, epoch + offset));
            if index == 1 {
                assert_eq!(slot.state().get(), epoch);
            }
        }
        let (slot, value) = idle.next().expect("idle last");
        assert_eq!((slot.index(), value), (2, epoch + 2));
        assert_eq!(slot.get::<1>(), Some(epoch + 6));
        slot.clear::<1>();
        assert!(idle.next().is_none());
        assert!(deferred.next().is_none());
    }
}

fn allocation<const N: usize, const Q: usize>(bytes: usize) {
    let cold = Tracker::begin();
    let queue = fifo::raw::Store::<u64, cell::Cell<u64>, N, ()>::try_new(4).expect("queue");
    let cold = cold.finish();
    assert_eq!((cold.allocations, cold.allocated_bytes), (1, bytes));
    assert_eq!((cold.deallocations, cold.deallocated_bytes), (0, 0));
    let slot = queue.try_entry(2).expect("slot");
    let hot = Tracker::begin();
    slot.push::<0>(1);
    slot.state().set(1);
    if Q != 0 {
        slot.push::<Q>(2);
    }
    let (taken, value) = queue.queue::<0>().next().expect("first plane");
    assert_eq!((taken.index(), value, taken.state().get()), (2, 1, 1));
    if Q == 0 {
        taken.push::<0>(2);
        slot.clear::<0>();
    } else {
        assert_eq!(taken.get::<Q>(), Some(2));
        taken.clear::<Q>();
    }
    hot.finish().assert_idle();
    let freed = Tracker::begin();
    drop(queue);
    freed.assert_freed(1, bytes);
}

#[test]
fn shared_allocates_once() {
    allocation::<1, 0>(96);
}

#[test]
fn shared_planes_allocate() {
    allocation::<2, 1>(160);
}

#[test]
fn shared_drops_state() {
    let freed = {
        let queue = fifo::raw::Store::<u64, planes::Bytes, 1, ()>::try_new(2).expect("state");
        let first = queue.try_entry(0).expect("first slot");
        *first.state().0.borrow_mut() = vec![1; 32];
        let slot = queue.try_entry(1).expect("second slot");
        *slot.state().0.borrow_mut() = vec![2; 64];
        slot.push::<0>(5);
        Tracker::begin()
    };
    freed.assert_freed(3, 192);
}

type Member<'k, 'd> = keyed::Node<&'k str, (), common::Owner<'d>>;
type Members<'k, 'd> = linked::Table<Rows<Member<'k, 'd>, 3>, Box<[Option<linked::Link>]>>;

fn seat(index: u32) -> NonZero<u32> {
    NonZero::new(index + 1).expect("seat")
}

fn fronts<'k>(pool: &Rows<Member<'k, '_>, 3>) -> [Option<&'k str>; 3] {
    [
        pool.first::<0>().map(Member::key).copied(),
        pool.first::<1>().map(Member::key).copied(),
        pool.first::<2>().map(Member::key).copied(),
    ]
}

fn at<'t, 'd>(table: &'t Members<'_, 'd>, index: u32) -> Option<&'t common::Owner<'d>> {
    Some(table.pool().lodged(seat(index))?.occupied()?.get().value())
}

#[test]
fn retains_members() {
    let [drops, beta, gamma] = [const { cell::Cell::new(Some(0)) }; 3];
    let mut table = Members::try_new(map::Plan::new(3).expect("plan")).expect("table");
    let alpha = Query::collision("alpha");
    let reused = Query::collision("beta");
    for (index, key) in [(2, alpha), (0, reused)] {
        let Some(map::Entry::Vacant(spare)) = Rows::at(&mut table, seat(index).into()) else {
            panic!("vacant row")
        };
        let place = spare.entry(key).vacant().expect("vacant key");
        let owner = common::Owner {
            drops: common::Counted(&drops),
            value: index as usize,
        };
        place.insert(((), owner));
    }
    assert_eq!(table.pool().limit(), 3);
    assert!(Rows::at(&mut table, seat(3).into()).is_none());
    let Some(map::Entry::Occupied(held)) = Rows::at(&mut table, seat(2).into()) else {
        panic!("held row")
    };
    assert_eq!(*held.get().key(), "alpha");
    let Some(map::Entry::Vacant(spare)) = Rows::at(&mut table, seat(1).into()) else {
        panic!("vacant row")
    };
    let found = spare.entry(alpha).occupied().expect("present key");
    assert_eq!((*found.get().key(), found.slot()), ("alpha", seat(2)));
    let address = ptr::from_ref(at(&table, 2).expect("physical slot"));
    assert_eq!(
        ptr::from_ref(table.get(alpha).expect("directory").value()),
        address
    );
    {
        let mut row = table.held(seat(2)).expect("row");
        let (_, side) = row.split();
        side.plane::<1>().vacant().expect("idle").push_back(());
        let (member, side) = row.split();
        let owner = member.value_mut();
        assert_eq!(ptr::from_mut(owner).cast_const(), address);
        owner.value = 7;
        side.plane::<2>().vacant().expect("idle").push_back(());
        owner.value = 8;
    }
    let neighbor = {
        let mut row = table.held(seat(0)).expect("neighbor");
        let (member, side) = row.split();
        side.plane::<2>().vacant().expect("idle").push_back(());
        ptr::from_ref(member.value())
    };
    let pool = table.pool();
    assert_eq!(fronts(pool), [Some("alpha"); 3]);
    let first = pool.first::<1>().expect("first plane");
    assert_eq!(ptr::from_ref(first.value()), address);
    let head = Rows::front::<2, false>(&mut table).expect("head");
    assert_eq!(head.slot(), seat(2));
    {
        let mut row = table.occupied(alpha).expect("row by key");
        let (_, side) = row.split();
        let _ = side.plane::<1>().occupied().expect("linked").unlink();
    }
    let pool = table.pool();
    assert_eq!(fronts(pool), [Some("alpha"), None, Some("alpha")]);
    assert!(pool.is_empty::<1>() && !pool.is_empty::<2>());
    let member = table.held(seat(2)).expect("physical row").into_inner();
    assert_eq!((*member.key(), member.value().value), ("alpha", 8));
    assert!(at(&table, 2).is_none());
    assert!(table.get(alpha).is_none());
    {
        let mut row = Rows::front::<2, false>(&mut table).expect("survivor");
        assert_eq!(row.slot(), seat(0));
        let (member, side) = row.split();
        assert_eq!(ptr::from_ref(member.value()), neighbor);
        let _ = side.plane::<2>().occupied().expect("linked").unlink();
    }
    let pool = table.pool();
    assert_eq!(fronts(pool), [Some("beta"), None, None]);
    assert!(!pool.is_empty::<0>() && pool.is_empty::<1>() && pool.is_empty::<2>());
    let sibling = Rows::front::<0, false>(&mut table)
        .expect("remaining head")
        .into_inner();
    assert_eq!((*sibling.key(), sibling.value().value), ("beta", 0));
    assert!(table.occupied(reused).is_none());
    assert_eq!(drops.get(), Some(0));
    drop((member, sibling));
    assert_eq!(drops.get(), Some(2));
    for (index, key, count) in [(2, reused, &beta), (1, Query::collision("gamma"), &gamma)] {
        let Some(map::Entry::Vacant(spare)) = Rows::at(&mut table, seat(index).into()) else {
            panic!("reused row")
        };
        let owner = common::Owner {
            drops: common::Counted(count),
            value: 3,
        };
        spare.push(key.make(((), owner)));
    }
    assert_eq!(ptr::from_ref(at(&table, 2).expect("same row")), address);
    let mut row = table.occupied(reused).expect("reused key");
    let plane = row.split().1.plane::<1>().vacant().expect("idle");
    plane.push_back(());
    assert_eq!(fronts(table.pool()), [Some("beta"), Some("beta"), None]);
    assert_eq!((beta.get(), gamma.get()), (Some(0), Some(0)));
    drop(table);
    assert_eq!(
        (drops.get(), beta.get(), gamma.get()),
        (Some(2), Some(1), Some(1))
    );
}

#[test]
fn paired_lanes() {
    use o3::depot::{arena::slab::key::Observation, queue::indexed::slab::Paired};
    use std::task::Poll;

    let queue = Paired::<u16, u8, (), (), (), u8>::try_new(capacity::Count::new(3)).expect("queue");
    let table = queue.table();
    drop(queue.try_reserve().expect("rollback"));
    let first = queue.try_reserve().expect("head").publish(1, (), None);
    let middle = queue.try_reserve().expect("middle").publish(2, (), None);
    let last = queue.try_reserve().expect("tail").publish(3, (), None);
    assert!(queue.is_full());
    assert_eq!(middle.cancel(), None);
    let (a, plan) = queue.take().expect("first");
    assert_eq!(plan, 1);
    table.try_defer(a, 4).expect("retry");
    assert!(table.is_deferred());
    assert_eq!(queue.take(), Some((a, 4)));
    assert!(!table.is_deferred());
    table.try_bind(a, 7).expect("bind");
    let (b, plan) = queue.take().expect("last");
    assert_eq!(plan, 3);
    table.try_bind(b, 8).expect("bind");
    assert!(table.try_accept(b).expect("accept"));
    drop(first);
    drop(last);
    assert!(table.has_cancel());
    table.try_detach(b).expect("remove tail");
    assert_eq!(table.cancelled(), Some((a, 7)));
    assert_eq!(table.cancelled(), None);
    let mut next = queue.try_reserve().expect("reuse").publish(5, (), None);
    let (key, _) = queue.take().expect("new");
    let actual = key.generation();
    let stale = table.try_close(a).err().expect("stale");
    assert_eq!(*stale.value(), a);
    assert_eq!(key.index(), a.index());
    assert_eq!(stale.discard(), Observation::Generation { actual });
    table.try_bind(key, 9).expect("bind");
    assert!(table.try_accept(key).expect("accept"));
    queue.try_settle(key, 6).expect("settle");
    let Poll::Ready((6, ticket)) = next.poll(()) else {
        panic!("ticket")
    };
    assert_eq!(ticket.key(), key);
    ticket.commit();
    table.try_detach(key).expect("active");
    assert!(!table.has_cancel());
    let held = queue.try_reserve().expect("held").publish(7, (), None);
    let (key, _) = queue.take().expect("detached");
    let actual = key.generation().checked_add(1).expect("next epoch");
    table.try_detach(key).expect("held");
    assert!(!table.try_fail(key).expect("done"));
    drop(held);
    let retired = table.try_close(key).err().expect("retired");
    assert_eq!(retired.discard(), Observation::Free { actual });
}
