pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::mem;

use common::{alloc::system::Tracker, depot::index::identity::Id};
use o3::depot::{
    array::Index,
    map::{self, keyed::exact::phase},
    queue::indexed::lanes::{Table, entry::raw::Slot},
};

#[test]
fn allocation_is_shared() {
    type Row<P, const N: usize> = Slot<'static, Id<'static>, u64, N, P>;
    let (table, calls) = Tracker::count(|| Table::<_, u64, 3>::try_new(map::Plan::fixed::<4>()));
    assert_eq!(calls, 1);
    let mut table = table.expect("four entries");
    assert_eq!(mem::size_of_val(&table), 5 * mem::size_of::<usize>());
    let size = 3 * mem::size_of::<usize>();
    assert_eq!(mem::size_of::<Row<phase::Occupied, 3>>(), size);
    assert_eq!(mem::size_of::<Row<phase::Vacant, 3>>(), size);
    assert_eq!(mem::size_of::<Row<phase::Vacant, 2>>(), size);
    assert_eq!(mem::size_of::<Option<Row<phase::Vacant, 2>>>(), size);
    let [first, second, third] = [0, 1, 2].map(|index| Id::try_new(index, 1).expect("key"));
    let ready = Index::at::<0>();
    let wait = Index::at::<1>();

    Tracker::assert_idle(|| {
        let entry = table.try_vacant(first).expect("vacant").insert(10);
        assert_eq!(entry.key(), first);
        assert!(entry.lane().is_none());
        assert_eq!(*entry.detach(), 10);
        for (key, value) in [(second, 20), (third, 30)] {
            table.try_vacant(key).expect("vacant").insert(value).idle();
        }
        for (key, lane) in [(first, ready), (second, ready), (third, wait)] {
            table.occupied(key).expect("inserted").move_to_back(lane);
        }
        let mut front = table.front(ready).expect("ready");
        assert_eq!(front.key(), first);
        front.move_to_back(ready);
        assert_eq!(table.front(ready).expect("rotated").key(), second);
        assert_eq!(table.back(ready), Some(first));
        assert_eq!(table.move_all(ready, wait), 2);
        let front = table.front(wait).expect("waiting");
        assert_eq!(front.key(), third);
        assert_eq!(front.remove(), 30);
        assert_eq!(table.front(wait).expect("moved").key(), second);
        assert_eq!(table.back(wait), Some(first));
        assert_eq!(table.move_all(wait, ready), 2);
        assert!(table.is_vacant(wait));
        assert_eq!(table.move_all(ready, ready), 0);
        assert_eq!(table.front(ready).expect("restored").key(), second);
        assert_eq!(table.back(ready), Some(first));
    });
}

#[test]
fn entries_are_atomic() {
    let mut table = Table::<_, usize, 2>::try_new(map::Plan::fixed::<2>()).expect("two entries");
    let [old, next] = [1, 2].map(|epoch| Id::try_new(0, epoch).expect("key"));
    let ready = Index::at::<0>();

    table.try_vacant(old).expect("vacant").insert(7).idle();
    let mut entry = table.occupied(old).expect("inserted");
    assert!(entry.lane().is_none());
    entry.move_to_back(ready);
    let entry = table.occupied(old).expect("linked");
    assert_eq!(entry.lane(), Some(ready));
    *entry.detach() = 8;
    assert_eq!(table.occupied(old).expect("edited").remove(), 8);
    assert!(table.occupied(old).is_none());

    table.try_vacant(next).expect("vacant").insert(9).idle();
    assert!(table.values().eq([&9]));
    assert_eq!(table.get(old), None);
    assert_eq!(table.get(next), Some(&9));
}

#[test]
fn withdraw_in_place() {
    let mut table = Table::<_, Box<u64>, 1>::try_new(map::Plan::fixed::<1>()).expect("one row");
    let key = Id::try_new(0, 1).expect("first key");
    let lane = Index::at::<0>();
    let mut row = table.try_vacant(key).expect("vacant").insert(Box::new(7));
    row.move_to_back(lane);
    let mut row = unsafe { row.assume_init() };
    assert!(row.lane() == Some(lane));
    let address = row.as_mut_ptr();
    let freed = Tracker::begin();
    let mut payload = row.into_payload();
    assert_eq!(std::ptr::NonNull::from(payload.get_mut()), address);
    assert_eq!(**payload, 7);
    drop(payload);
    freed.assert_freed(1, mem::size_of::<u64>());
    assert!(table.front(lane).is_none());
    assert!(table.is_empty());
    assert!(table.try_vacant(key).is_ok());
}

#[test]
fn removes_before_drop() {
    let mut table = Table::<_, Box<u64>, 1>::try_new(map::Plan::fixed::<2>()).expect("two rows");
    let [first, second] = [0, 1].map(|index| Id::try_new(index, 1).expect("key"));
    let lane = Index::at::<0>();
    for (key, value) in [(first, 7), (second, 11)] {
        let mut vacant = table.try_vacant(key).expect("vacant");
        unsafe { vacant.as_mut_ptr().as_ptr().write(Box::new(value)) };
        unsafe { vacant.assume_init() }.move_to_back(lane);
    }
    let front = table.front(lane).expect("first");
    let freed = Tracker::begin();
    assert_eq!(*front.remove(), 7);
    freed.assert_freed(1, mem::size_of::<u64>());
    assert_eq!(table.front(lane).expect("remaining").key(), second);
    assert_eq!(table.back(lane), Some(second));
    assert!(table.get(first).is_none());
    assert_eq!(table.len(), 1);
    let freed = Tracker::begin();
    table.clear();
    freed.assert_freed(1, mem::size_of::<u64>());
    assert!(table.is_vacant(lane));
}
