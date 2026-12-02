use o3::depot::array::Index;
pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::mem;

use common::{alloc::system::Tracker, depot::index::key::Id};
use o3::depot::{
    capacity,
    queue::indexed::lanes::{self, entry},
};

#[test]
fn allocation_is_shared() {
    const LANES: usize = 3;
    let (table, counts) = Tracker::measure(|| {
        lanes::Table::<Id<'static>, u64, LANES>::try_new(capacity::Count::new(4))
    });
    assert_eq!(counts[0], 1);
    let mut table = (table).expect("the four-entry lane table must allocate");
    assert_eq!(mem::size_of_val(&table), 5 * mem::size_of::<usize>());
    assert_eq!(
        mem::size_of::<entry::raw::Slot<'static, Id<'static>, u64, LANES, true>>(),
        3 * mem::size_of::<usize>()
    );
    assert_eq!(
        mem::size_of::<entry::raw::Slot<'static, Id<'static>, u64, LANES, false>>(),
        3 * mem::size_of::<usize>()
    );
    let first = Id::try_new(0, 1).expect("identity components fit");
    let second = Id::try_new(1, 1).expect("identity components fit");
    let third = Id::try_new(2, 1).expect("identity components fit");
    let ready = Index::at::<0>();
    let wait = Index::at::<1>();

    let (_, counts) = Tracker::measure(|| {
        let vacant = (table.try_vacant(first)).expect("first key is vacant");
        let entry = vacant.insert(10);
        assert!(entry.key() == first);
        assert!(entry.lane().is_none());
        assert_eq!(*entry.into_mut(), 10);
        table
            .try_vacant(second)
            .expect("the selected slot must be vacant")
            .insert(20)
            .unlink::<false>();
        table
            .try_vacant(third)
            .expect("the selected slot must be vacant")
            .insert(30)
            .unlink::<false>();
        for (key, lane) in [(first, ready), (second, ready), (third, wait)] {
            table
                .entry(key)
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
    assert_eq!(counts, [0; 4]);

    assert!(table.front(wait).map(|entry| entry.key()) == Some(third));
    assert_eq!(table.front(wait).map(|entry| entry.remove()), Some(30));
    assert!(table.front(wait).map(|entry| entry.key()) == Some(second));
    assert!(table.back(wait) == Some(first));
}

#[test]
fn entries_are_atomic() {
    let mut table = (lanes::Table::<Id<'static>, usize, 2>::try_new(capacity::Count::new(2)))
        .expect("the two-entry lane table must allocate");
    let old = Id::try_new(0, 1).expect("identity components fit");
    let next = Id::try_new(0, 2).expect("identity components fit");
    let ready = Index::at::<0>();

    table
        .try_vacant(old)
        .expect("the selected slot must be vacant")
        .insert(7)
        .unlink::<false>();
    assert!(table.entry(old).map(|entry| entry.lane()) == Some(None));
    table
        .entry(old)
        .expect("inserted generation exists")
        .move_to_back(ready);
    assert!(table.entry(old).map(|entry| entry.lane()) == Some(Some(ready)));
    *table
        .entry(old)
        .expect("linked generation exists")
        .into_mut() = 8;
    assert_eq!(table.entry(old).map(|entry| entry.remove()), Some(8));
    assert!(table.entry(old).map(|entry| entry.lane()).is_none());

    table
        .try_vacant(next)
        .expect("the selected slot must be vacant")
        .insert(9)
        .unlink::<false>();
    assert!(table.key_at(0) == Some(next));
    assert_eq!(table.get(old), None);
    assert_eq!(table.get(next), Some(&9));
}

#[test]
fn removes_before_drop() {
    let mut table = (lanes::Table::<Id<'static>, Box<u64>, 1>::try_new(capacity::Count::new(2)))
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

#[test]
fn retains_schedule() {
    let mut table = lanes::Table::<Id<'_>, u64, 2>::try_new(capacity::Count::new(2))
        .expect("lane table allocates");
    let key = Id::try_new(1, 7).expect("identity components fit");
    let ready = Index::at::<0>();
    let ((), counts) = Tracker::measure(|| {
        let vacant = (table.try_vacant(key)).expect("direct key must retain its complete identity");

        let mut occupied = vacant.insert(11);
        *occupied.get_mut() += 2;
        occupied.move_to_back(ready);
        let rejected = Id::try_new(1, 8).expect("identity components fit");
        assert!(table.try_vacant(rejected).is_err());
        let front = table
            .front(ready)
            .expect("the original schedule remains linked");
        assert!(front.key() == key);
        assert_eq!(front.remove(), 13);
    });
    assert_eq!(counts, [0; 4]);
    assert_eq!(table.len(), 0);
    assert!(table.is_vacant(ready));
    assert_eq!(
        mem::size_of::<entry::raw::Slot<'_, Id<'_>, u64, 2, false>>(),
        3 * mem::size_of::<usize>()
    );
    assert_eq!(
        mem::size_of::<Option<entry::raw::Slot<'_, Id<'_>, u64, 2, false>>>(),
        3 * mem::size_of::<usize>()
    );
}
