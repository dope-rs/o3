use o3::depot::array::Index;
pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::mem;

use common::{alloc::system::Tracker, depot::index::key::Id};
use o3::depot::{
    map::{self, keyed::exact::phase},
    queue::indexed::lanes::{self, entry},
};

#[test]
fn allocation_is_shared() {
    const LANES: usize = 3;
    let (table, counts) = Tracker::measure(|| {
        lanes::Table::<Id<'static>, u64, LANES>::try_new(map::Plan::fixed::<4>())
    });
    assert_eq!(counts[0], 1);
    let mut table = (table).expect("the four-entry lane table must allocate");
    assert_eq!(mem::size_of_val(&table), 5 * mem::size_of::<usize>());
    assert_eq!(
        mem::size_of::<entry::raw::Slot<'static, Id<'static>, u64, LANES, phase::Occupied>>(),
        3 * mem::size_of::<usize>()
    );
    assert_eq!(
        mem::size_of::<entry::raw::Slot<'static, Id<'static>, u64, LANES, phase::Vacant>>(),
        3 * mem::size_of::<usize>()
    );
    type Vacancy = entry::raw::Slot<'static, Id<'static>, u64, 2, phase::Vacant>;
    assert_eq!(mem::size_of::<Vacancy>(), 3 * mem::size_of::<usize>());
    assert_eq!(mem::size_of::<Option<Vacancy>>(), mem::size_of::<Vacancy>());
    let first = Id::try_new(0, 1).expect("identity components fit");
    let second = Id::try_new(1, 1).expect("identity components fit");
    let third = Id::try_new(2, 1).expect("identity components fit");
    let ready = Index::at::<0>();
    let wait = Index::at::<1>();

    Tracker::assert_idle(|| {
        let vacant = (table.try_vacant(first)).expect("first key is vacant");
        let entry = vacant.insert(10);
        assert!(entry.key() == first);
        assert!(entry.lane().is_none());
        assert_eq!(*entry.detach(), 10);
        table
            .try_vacant(second)
            .expect("the selected slot must be vacant")
            .insert(20)
            .idle();
        table
            .try_vacant(third)
            .expect("the selected slot must be vacant")
            .insert(30)
            .idle();
        for (key, lane) in [(first, ready), (second, ready), (third, wait)] {
            table
                .occupied(key)
                .expect("inserted entry exists")
                .move_to_back(lane);
        }
        assert!(table.front(ready).map(|entry| entry.key()) == Some(first));
        table
            .front(ready)
            .expect("ready lane retains its front")
            .move_to_back(ready);
        assert!(table.front(ready).map(|entry| entry.key()) == Some(second));
        assert!(table.back(ready) == Some(first));
        assert_eq!(table.move_all(ready, wait), 2);
    });

    assert!(table.front(wait).map(|entry| entry.key()) == Some(third));
    assert_eq!(table.front(wait).map(|entry| entry.remove()), Some(30));
    assert!(table.front(wait).map(|entry| entry.key()) == Some(second));
    assert!(table.back(wait) == Some(first));
}

#[test]
fn entries_are_atomic() {
    let mut table = (lanes::Table::<Id<'static>, usize, 2>::try_new(map::Plan::fixed::<2>()))
        .expect("the two-entry lane table must allocate");
    let old = Id::try_new(0, 1).expect("identity components fit");
    let next = Id::try_new(0, 2).expect("identity components fit");
    let ready = Index::at::<0>();

    table
        .try_vacant(old)
        .expect("the selected slot must be vacant")
        .insert(7)
        .idle();
    assert!(table.occupied(old).map(|entry| entry.lane()) == Some(None));
    table
        .occupied(old)
        .expect("inserted generation exists")
        .move_to_back(ready);
    assert!(table.occupied(old).map(|entry| entry.lane()) == Some(Some(ready)));
    *table
        .occupied(old)
        .expect("linked generation exists")
        .detach() = 8;
    assert_eq!(table.occupied(old).map(|entry| entry.remove()), Some(8));
    assert!(table.occupied(old).map(|entry| entry.lane()).is_none());

    table
        .try_vacant(next)
        .expect("the selected slot must be vacant")
        .insert(9)
        .idle();
    assert!(table.values().eq([&9]));
    assert_eq!(table.get(old), None);
    assert_eq!(table.get(next), Some(&9));
}

#[test]
fn removes_before_drop() {
    let mut table = (lanes::Table::<Id<'static>, Box<u64>, 1>::try_new(map::Plan::fixed::<2>()))
        .expect("two occupied values must allocate");
    let first = Id::try_new(0, 1).expect("identity components fit");
    let second = Id::try_new(1, 1).expect("identity components fit");
    let lane = Index::at::<0>();
    for (key, value) in [(first, 7), (second, 11)] {
        let mut vacant = (table.try_vacant(key)).expect("distinct keys must be vacant");
        unsafe { vacant.as_mut_ptr().as_ptr().write(Box::new(value)) };
        unsafe { vacant.assume_init() }.move_to_back(lane);
    }
    let front = (table.front(lane)).expect("first value must be linked");
    let ((), counts) = Tracker::measure(|| {
        let value = front.remove();
        assert_eq!(*value, 7);
    });
    assert_eq!(counts, [0, 0, 1, mem::size_of::<u64>()]);
    assert!(table.front(lane).map(|front| front.key()) == Some(second));
    assert!(table.back(lane) == Some(second));
    assert!(table.get(first).is_none());
    assert_eq!(table.len(), 1);
    let ((), counts) = Tracker::measure(|| table.clear());
    assert_eq!(counts, [0, 0, 1, mem::size_of::<u64>()]);
    assert!(table.is_vacant(lane));
}
