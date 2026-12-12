pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{array, cell, collections::VecDeque, num::NonZero, ptr};

use common::{alloc::system::Tracker, depot::model::Lcg};
use o3::{
    alloc,
    depot::{
        index::Initialized,
        map::{
            self,
            keyed::{
                self, linked,
                pool::{self, Pool},
            },
        },
        queue::indexed::{
            self,
            fifo::store,
            planes::{self, Front},
        },
        raw::Proof,
    },
};

#[test]
fn rejects_bounds() {
    for capacity in [0, 1, 3] {
        let queue = store::Store::<u64, (), 1, ()>::try_new(capacity).expect("queue");
        for index in [capacity, usize::MAX] {
            let error = queue.try_entry(index).err().expect("outside allocation");
            assert_eq!(error, indexed::Bounds { index, capacity });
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
        Tracker::assert_idle(|| {
            slot.push::<0>(1);
            slot.state().set(1);
            let (taken, observed) = queue.queue::<0>().next().expect("queued slot");
            assert_eq!((taken.index(), observed, taken.state().get()), (2, 1, 1));
            taken.push::<0>(2);
            slot.clear::<0>();
        });
        Tracker::begin()
    };
    freed.assert_freed(1, 96);
}

struct Bytes(cell::RefCell<Vec<u8>>);

impl alloc::Blank for Bytes {
    const BLANK: Self = Self(cell::RefCell::new(Vec::new()));
}

#[test]
fn shared_drops_state() {
    let freed = {
        let queue = store::Store::<u64, Bytes, 1, ()>::try_new(2).expect("resident state");
        *queue.try_entry(0).expect("first slot").state().0.borrow_mut() = vec![1; 32];
        let slot = queue.try_entry(1).expect("second slot");
        *slot.state().0.borrow_mut() = vec![2; 64];
        slot.push::<0>(5);
        Tracker::begin()
    };
    freed.assert_freed(3, 192);
}

#[test]
fn shared_planes_allocate() {
    let freed = {
        let (created, cold) =
            Tracker::measure(|| store::Store::<u64, cell::Cell<u64>, 2, ()>::try_new(4));
        let queue = created.expect("co-owned planes");
        assert_eq!(cold, [1, 160, 0, 0]);
        let slot = queue.try_entry(2).expect("admitted slot");
        Tracker::assert_idle(|| {
            slot.push::<0>(1);
            slot.push::<1>(2);
            let (taken, observed) = queue.queue::<0>().next().expect("first plane");
            assert_eq!((taken.index(), observed, taken.get::<1>()), (2, 1, Some(2)));
            taken.clear::<1>();
        });
        Tracker::begin()
    };
    freed.assert_freed(1, 160);
}

struct Member<'k, 'd> {
    key: &'k str,
    owner: common::Owner<'d>,
}

#[derive(Clone, Copy)]
struct Name<'k>(&'k str);

type Members<'k, 'd> = linked::Table<planes::Rows<Member<'k, 'd>, 3>, Box<[Option<linked::Link>]>>;

impl keyed::Cell for Member<'_, '_> {
    fn home(&self) -> u64 {
        0
    }
}

impl<'k, 'd> keyed::Probe<Member<'k, 'd>> for Name<'k> {
    fn hash(self) -> u64 {
        0
    }

    fn same<'r>(self, item: &'r Member<'k, 'd>) -> Option<&'r Member<'k, 'd>> {
        (item.key == self.0).then_some(item)
    }
}

impl<'k, 'd> keyed::Key<Member<'k, 'd>> for Name<'k> {
    type Rest = common::Owner<'d>;

    fn make(self, owner: common::Owner<'d>) -> Member<'k, 'd> {
        Member { key: self.0, owner }
    }
}

fn seat(index: u32) -> NonZero<u32> {
    NonZero::new(index + 1).expect("seat")
}

fn fronts<'k>(table: &Members<'k, '_>) -> [Option<&'k str>; 3] {
    [
        table.pool().front::<0>().map(|member| member.key),
        table.pool().front::<1>().map(|member| member.key),
        table.pool().front::<2>().map(|member| member.key),
    ]
}

fn at<'t, 'd>(table: &'t Members<'_, 'd>, index: u32) -> Option<&'t common::Owner<'d>> {
    match table.pool().lodged(seat(index))? {
        map::Entry::Occupied(row) => Some(&row.get().owner),
        map::Entry::Vacant((_, never)) => match never {},
    }
}

#[test]
fn retains_members() {
    let drops = cell::Cell::new(Some(0));
    let mut table = Members::try_new(map::Plan::new(3).expect("plan")).expect("table");
    for (index, key) in [(2, "alpha"), (0, "beta")] {
        let Ok(map::Entry::Vacant(spare)) = linked::Spare::at(&mut table, seat(index)) else {
            panic!("vacant row")
        };
        let map::Entry::Vacant(place) = spare.entry(Name(key)) else {
            panic!("vacant key")
        };
        place.insert(common::Owner {
            drops: common::Counted(&drops),
            value: index as usize,
        });
    }
    assert_eq!(table.pool().limit(), 3);
    assert!(matches!(
        linked::Spare::at(&mut table, seat(3)),
        Err(pool::Outside)
    ));
    let Ok(map::Entry::Occupied(held)) = linked::Spare::at(&mut table, seat(2)) else {
        panic!("held row")
    };
    assert_eq!(held.get().key, "alpha");
    let Ok(map::Entry::Vacant(spare)) = linked::Spare::at(&mut table, seat(1)) else {
        panic!("vacant row")
    };
    let map::Entry::Occupied(found) = spare.entry(Name("alpha")) else {
        panic!("present key")
    };
    assert_eq!((found.get().key, found.slot()), ("alpha", seat(2)));
    let address = ptr::from_ref(at(&table, 2).expect("physical slot"));
    assert_eq!(
        ptr::from_ref(&table.get(Name("alpha")).expect("directory").owner),
        address
    );
    {
        let mut row = table.held(seat(2)).expect("row");
        let (_, side) = row.split();
        let map::Entry::Vacant(plane) = side.plane::<1>() else {
            panic!("unlinked plane")
        };
        plane.push_back(());
        let (member, side) = row.split();
        assert_eq!(ptr::from_mut(&mut member.owner).cast_const(), address);
        member.owner.value = 7;
        let map::Entry::Vacant(plane) = side.plane::<2>() else {
            panic!("unlinked plane")
        };
        plane.push_back(());
        member.owner.value = 8;
    }
    assert_eq!(fronts(&table), [Some("alpha"); 3]);
    assert_eq!(
        ptr::from_ref(&table.pool().front::<1>().expect("first plane").owner),
        address
    );
    assert_eq!(
        table.front::<2>().expect("head").get().slot(),
        seat(2)
    );
    {
        let mut row = table.occupied(Name("alpha")).expect("row by key");
        let (_, side) = row.split();
        let map::Entry::Occupied(plane) = side.plane::<1>() else {
            panic!("linked plane")
        };
        let _ = plane.unlink();
    }
    assert_eq!(fronts(&table), [Some("alpha"), None, Some("alpha")]);
    assert!(table.pool().is_empty::<1>() && !table.pool().is_empty::<2>());
    let member = table.held(seat(2)).expect("physical row").into_inner();
    assert_eq!((member.key, member.owner.value), ("alpha", 8));
    assert!(at(&table, 2).is_none());
    assert!(table.get(Name("alpha")).is_none());
    assert_eq!(fronts(&table), [Some("beta"), None, None]);
    assert!(
        !table.pool().is_empty::<0>()
            && table.pool().is_empty::<1>()
            && table.pool().is_empty::<2>()
    );
    let sibling = table
        .front::<0>()
        .expect("remaining head")
        .into_inner()
        .into_inner();
    assert_eq!((sibling.key, sibling.owner.value), ("beta", 0));
    assert!(table.occupied(Name("beta")).is_none());
    assert_eq!(drops.get(), Some(0));
    drop((member, sibling));
    assert_eq!(drops.get(), Some(2));
    let Ok(map::Entry::Vacant(spare)) = linked::Spare::at(&mut table, seat(2)) else {
        panic!("reused row")
    };
    spare.push(Member {
        key: "beta",
        owner: common::Owner {
            drops: common::Counted(&drops),
            value: 3,
        },
    });
    assert_eq!(
        ptr::from_ref(at(&table, 2).expect("same row")),
        address
    );
    assert!(table.occupied(Name("beta")).is_some());
    drop(table);
    assert_eq!(drops.get(), Some(3));
}
