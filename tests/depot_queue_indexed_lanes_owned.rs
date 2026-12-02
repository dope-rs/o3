use o3::depot::array::Index;
pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::cell::Cell;

use common::{Counted, Owner, alloc::system::Tracker, depot::index::key::Id};
use o3::depot::{capacity, queue::indexed::lanes};

#[test]
fn destinations_are_exact() {
    let drops = Cell::new(Some(0));
    let first = Id::try_new(0, 1).expect("identity components fit");
    let second = Id::try_new(1, 1).expect("identity components fit");
    let ready = Index::at::<0>();
    let waiting = Index::at::<1>();
    let mut table = (lanes::Table::<Id<'static>, Owner<'_>, 2>::try_new(capacity::Count::new(2)))
        .expect("the two-slot lane transition table must allocate");
    table
        .try_vacant(first)
        .expect("first key is vacant")
        .insert(Owner {
            drops: Counted(&drops),
            value: 7,
        })
        .move_to_back(ready);
    table
        .try_vacant(second)
        .expect("second key is vacant")
        .insert(Owner {
            drops: Counted(&drops),
            value: 11,
        })
        .move_to_back(ready);

    let (removed, counts) = Tracker::measure(|| {
        let mut front = table.front(ready).expect("ready lane has its first entry");
        let value = front.get_mut();
        assert_eq!(value.value, 7);
        value.value = 9;
        assert!(table.front(ready).map(|front| front.key()) == Some(first));
        let stale = Id::try_new(0, 2).expect("identity components fit");
        assert!(table.try_vacant(stale).is_err());
        assert_eq!(drops.get(), Some(0));

        let mut front = table
            .front(ready)
            .expect("ready lane retains its first entry");
        front.move_to_back(waiting);
        assert!(table.front(ready).map(|front| front.key()) == Some(second));
        assert!(table.front(waiting).map(|front| front.key()) == Some(first));

        let front = table
            .front(ready)
            .expect("ready lane retains its second entry");
        front.unlink::<false>();

        let front = table
            .front(waiting)
            .expect("waiting lane retains its first entry");
        front.remove().value
    });

    assert_eq!(counts, [0; 4]);
    assert_eq!(removed, 9);
    assert!(table.is_vacant(ready));
    assert!(table.is_vacant(waiting));
    assert!(table.entry(second).map(|entry| entry.lane()) == Some(None));
    assert!(table.try_vacant(first).is_ok());
    assert_eq!(drops.get(), Some(1));
    let (seen, counts) = Tracker::measure(|| {
        let entry = table
            .entry(second)
            .expect("the retained key must remain occupied");
        entry.remove().value
    });
    assert_eq!(counts, [0; 4]);
    assert_eq!(seen, 11);
    assert_eq!(drops.get(), Some(2));
}
