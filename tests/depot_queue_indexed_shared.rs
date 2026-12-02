pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{array, cell, collections::VecDeque, mem, ptr};

use common::{
    alloc::system::{Activity, Tracker},
    depot::model::Lcg,
};
use o3::depot::{
    index::Initialized,
    map,
    queue::indexed::{fifo::store, planes, shared},
    raw::Proof,
};

#[test]
fn rejects_bounds() {
    for capacity in [0, 1, 3] {
        let queue = store::Store::<u64, (), 1, ()>::try_new(capacity).expect("queue");
        for index in [capacity, usize::MAX] {
            let error = queue.try_entry(index).err().expect("outside allocation");
            assert_eq!(error, shared::Bounds { index, capacity });
        }
        assert!(queue.queue::<0>().next().is_none());
    }
}

#[test]
fn retains_slots() {
    let queue = store::Store::<u64, cell::Cell<u64>, 1, ()>::try_new(7).expect("queue");
    let slots: [_; 7] = array::from_fn(|index| queue.try_entry(index).expect("slot"));
    let mut pending = VecDeque::new();
    let mut values = [None; 7];
    let mut rng = Lcg::<1>::new(41_u64);
    for step in 0..50_000 {
        let state = rng.advance();
        let index = (state >> 32) as usize % slots.len();
        match state % 4 {
            0 | 1 => {
                pending.retain(|&old| old != index);
                pending.push_back(index);
                values[index] = Some(step);
                slots[index].push::<0>(step);
                slots[index].state().set(step);
            }
            2 => {
                pending.retain(|&old| old != index);
                values[index] = None;
                slots[index].clear::<0>();
            }
            _ => match pending.pop_front() {
                Some(index) => {
                    let (observed, state, value) =
                        queue.queue::<0>().pop_front().expect("pending value");
                    assert_eq!(observed, index);
                    assert_eq!(Some(value), values[index].take());
                    assert_eq!(state.get(), value);
                    assert!(slots[index].get::<0>().is_none());
                }
                None => assert!(queue.queue::<0>().next().is_none()),
            },
        }
        for (slot, expected) in slots.iter().zip(values) {
            assert_eq!(slot.get::<0>(), expected);
        }
    }
}

#[test]
fn retains_snapshots() {
    let queue = store::Store::<u64, cell::Cell<u64>, 1, ()>::try_new(1).expect("queue");
    let first = queue.try_entry(0).expect("first borrow");
    // SAFETY: first retains this initialized physical slot in the same queue.
    let second = unsafe { Proof::<_, Initialized<()>>::new((&queue, first.index())) }.into();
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
fn keeps_planes_independent() {
    let queue = store::Store::<u64, cell::Cell<u64>, 2, ()>::try_new(3).expect("resident queues");
    let first = queue.try_entry(0).expect("first");
    let second = queue.try_entry(1).expect("second");
    let last = queue.try_entry(2).expect("last");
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
        let (slot, value) = queue.queue::<0>().next().expect("idle second");
        assert_eq!((slot.index(), value), (1, epoch + 1));
        slot.state().set(epoch);
        let (slot, value) = queue.queue::<1>().next().expect("deferred first");
        assert_eq!((slot.index(), value), (0, epoch + 4));
        let (slot, value) = queue.queue::<1>().next().expect("deferred second");
        assert_eq!(
            (slot.index(), value, slot.state().get()),
            (1, epoch + 5, epoch)
        );
        let (slot, value) = queue.queue::<0>().next().expect("idle last");
        assert_eq!((slot.index(), value), (2, epoch + 2));
        assert_eq!(slot.get::<1>(), Some(epoch + 6));
        slot.clear::<1>();
        assert!(queue.queue::<0>().next().is_none());
        assert!(queue.queue::<1>().next().is_none());
    }
}

#[test]
fn shared_allocates_once() {
    let freed = {
        let (created, cold) =
            Tracker::measure(|| store::Store::<u64, cell::Cell<u64>, 1, ()>::try_new(4));
        let queue = created.expect("four resident slots");
        assert_eq!(cold, [1, 96, 0, 0]);
        let slot = queue.try_entry(2).expect("admitted slot");
        let ((), hot) = Tracker::measure(|| {
            for value in 0..1_000 {
                slot.push::<0>(value);
                slot.state().set(value);
                let (taken, observed) = queue.queue::<0>().next().expect("queued slot");
                assert_eq!(
                    (taken.index(), observed, taken.state().get()),
                    (2, value, value)
                );
                taken.push::<0>(value + 1);
                slot.clear::<0>();
            }
        });
        assert_eq!(hot, [0; 4]);
        Tracker::begin()
    };
    let freed = freed.finish();
    assert_eq!(
        freed,
        Activity {
            deallocations: 1,
            deallocated_bytes: 96,
            ..Activity::default()
        }
    );
}

#[test]
fn shared_drops_state() {
    let freed = {
        let queue =
            store::Store::<u64, cell::RefCell<Vec<u8>>, 1, ()>::try_new(2).expect("resident state");
        *queue.try_entry(0).expect("first slot").state().borrow_mut() = vec![1; 32];
        let slot = queue.try_entry(1).expect("second slot");
        *slot.state().borrow_mut() = vec![2; 64];
        slot.push::<0>(5);
        Tracker::begin()
    };
    let freed = freed.finish();
    assert_eq!(
        freed,
        Activity {
            deallocations: 3,
            deallocated_bytes: 192,
            ..Activity::default()
        }
    );
}

#[test]
fn shared_planes_allocate() {
    let freed = {
        let (created, cold) =
            Tracker::measure(|| store::Store::<u64, cell::Cell<u64>, 2, ()>::try_new(4));
        let queue = created.expect("co-owned planes");
        assert_eq!(cold, [1, 160, 0, 0]);
        let slot = queue.try_entry(2).expect("admitted slot");
        let ((), hot) = Tracker::measure(|| {
            for value in 0..1_000 {
                slot.push::<0>(value);
                slot.push::<1>(value + 1);
                let (taken, observed) = queue.queue::<0>().next().expect("first plane");
                assert_eq!((taken.index(), observed), (2, value));
                assert_eq!(taken.get::<1>(), Some(value + 1));
                taken.clear::<1>();
            }
        });
        assert_eq!(hot, [0; 4]);
        Tracker::begin()
    };
    let freed = freed.finish();
    assert_eq!(
        freed,
        Activity {
            deallocations: 1,
            deallocated_bytes: 160,
            ..Activity::default()
        }
    );
}

#[test]
fn retains_forgotten_plane() {
    let drops = cell::Cell::new(Some(0));
    let mut store = store::Store::<(), _, 1>::try_seed(1, |index| common::Owner {
        drops: common::Counted(&drops),
        value: index,
    })
    .expect("resident");
    let address = ptr::from_ref(store.get(0).expect("slot").state());
    {
        let mut slot = store.entry(0).expect("resident");
        slot.get_mut().value = 7;
        slot.plane::<0>().link_back();
    }
    {
        let (resident, plane) = store.front_entry::<0>().expect("front");
        assert_eq!(ptr::from_mut(resident).cast_const(), address);
        resident.value += 1;
        mem::forget(plane);
        resident.value += 1;
    }
    assert_eq!(store.get(0).expect("slot").state().value, 9);
    assert_eq!(store.queue::<0>().len(), 1);
    assert_eq!(drops.get(), Some(0));
    drop(store);
    assert_eq!(drops.get(), Some(1));
}

#[test]
fn retains_members() {
    let drops = cell::Cell::new(Some(0));
    let mut table =
        planes::Table::<&str, _, 3>::try_new(map::Plan::new(3).expect("plan")).expect("table");
    for (index, key) in [(2, "alpha"), (0, "beta")] {
        table
            .try_vacant::<str>(index, 0, key)
            .expect("vacant")
            .insert(common::Owner {
                drops: common::Counted(&drops),
                value: index,
            });
    }
    assert!(matches!(
        table.try_vacant::<str>(3, 0, "alpha"),
        Err(planes::Error::Bounds {
            key: "alpha",
            index: 3,
            capacity: 3
        })
    ));
    assert!(matches!(
        table.try_vacant::<str>(2, 0, "beta"),
        Err(planes::Error::Occupied {
            key: "beta",
            stored: "alpha",
            index: 2
        })
    ));
    assert!(matches!(
        table.try_vacant::<str>(1, 0, "alpha"),
        Err(planes::Error::Key {
            key: "alpha",
            stored: "alpha",
            index: 1
        })
    ));
    let address = ptr::from_ref(table.at(2).expect("physical slot").get());
    assert_eq!(
        ptr::from_ref(table.get(0, "alpha").expect("directory").get()),
        address
    );
    {
        let mut row = table.slot(2).expect("row");
        row.plane::<1>().link_back();
        let (value, plane) = row.split::<2>();
        assert_eq!(ptr::from_mut(value).cast_const(), address);
        value.value = 7;
        plane.link_back();
        value.value = 8;
    }
    assert_eq!(
        [
            table.len_in::<0>(),
            table.len_in::<1>(),
            table.len_in::<2>()
        ],
        [2, 1, 1]
    );
    table.front_entry::<1>().expect("first plane").pop();
    assert_eq!(
        [
            table.len_in::<0>(),
            table.len_in::<1>(),
            table.len_in::<2>()
        ],
        [2, 0, 1]
    );
    let (key, value) = table.front_entry::<0>().expect("physical row").remove();
    assert_eq!((key, value.value), ("alpha", 8));
    assert!(table.at(2).is_none());
    assert!(table.get(0, "alpha").is_none());
    assert_eq!(
        [
            table.len_in::<0>(),
            table.len_in::<1>(),
            table.len_in::<2>()
        ],
        [1, 0, 0]
    );
    let (key, sibling) = table.entry(0, "beta").expect("shifted directory").remove();
    assert_eq!((key, sibling.value), ("beta", 0));
    assert_eq!(drops.get(), Some(0));
    drop((value, sibling));
    assert_eq!(drops.get(), Some(2));
    table
        .try_vacant::<str>(2, 0, "beta")
        .expect("reused row")
        .insert(common::Owner {
            drops: common::Counted(&drops),
            value: 3,
        });
    assert_eq!(ptr::from_ref(table.at(2).expect("same row").get()), address);
    drop(table);
    assert_eq!(drops.get(), Some(3));
}

#[test]
fn reuses_cleared_residents() {
    let drops = [cell::Cell::new(Some(0)), cell::Cell::new(Some(0))];
    let mut store = store::Store::<(), _, 1>::try_seed(2, |index| common::Owner {
        drops: common::Counted(&drops[index]),
        value: index,
    })
    .expect("seeded residents");
    for index in 0..2 {
        store
            .entry(index)
            .expect("resident")
            .plane::<0>()
            .link_back();
    }
    assert_eq!(store.queue::<0>().first().expect("first seed").value, 0);
    store.clear::<0>();
    assert!(store.queue::<0>().first().is_none());
    assert_eq!([drops[0].get(), drops[1].get()], [Some(0); 2]);
    for resident in store.iter_mut() {
        resident.value += 10;
    }
    store
        .entry(1)
        .expect("idle resident")
        .plane::<0>()
        .link_back();
    assert_eq!(
        store.queue::<0>().first().expect("reused membership").value,
        11
    );
    assert_eq!(store.get(0).expect("retained seed").state().value, 10);
    drop(store);
    assert_eq!([drops[0].get(), drops[1].get()], [Some(1); 2]);
}
