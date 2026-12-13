use std::num::NonZero;

use o3::{
    alloc::{self, array::Plan},
    depot::{array, capacity::Count},
};

#[test]
fn partitions_shared_slots() -> Result<(), alloc::Error> {
    let mut rows = Plan::try_new(Count::new(8))?.try_allocate(())?.defaults();
    rows.copy_from_slice(&[0, 1, 2, 3, 4, 5, 6, 7]);
    let map = array::raw::Groups::new(rows);
    let two = NonZero::new(2).expect("two");
    let three = NonZero::new(3).expect("three");
    assert_eq!(map.try_restore(9), Err(9));
    assert_eq!(map.reserve(), Some(0));
    assert!(map.try_insert(1, three).expect("head").eq([1, 2, 3]));
    assert!(map.try_insert(2, two).expect("middle").eq([4, 5]));
    assert!(map.try_insert(255, two).expect("tail").eq([6, 7]));
    assert_eq!(map.counts(), (7, 1));
    assert_eq!(map.get(1, 3), None);
    assert_eq!(map.reserve(), None);
    assert_eq!(
        map.try_insert(1, two).err(),
        Some(array::raw::GroupError::Occupied)
    );
    assert_eq!(
        map.try_insert(3, two).err(),
        Some(array::raw::GroupError::Capacity { available: 0 })
    );
    let stale = map.entries(2).expect("old span");
    let mut gone = map.remove(2).expect("remove");
    assert_eq!(gone.next(), Some(4));
    map.try_restore(4).expect("reusable");
    assert!(gone.eq([5]));
    assert!(stale.eq([6, 7]));
    assert_eq!(map.get(2, 0), None);
    assert_eq!(map.get(255, 1), Some(7));
    map.try_restore(0).expect("returned");
    assert!(map.try_insert(2, two).expect("reuse").eq([0, 4]));
    for value in map.remove(1).expect("head") {
        map.try_restore(value).expect("free");
    }
    assert_eq!(map.counts(), (4, 1));
    assert_eq!(
        [map.reserve(), map.reserve(), map.reserve()],
        [Some(3), Some(2), Some(1)]
    );
    assert_eq!(map.reserve(), None);

    let rows = Plan::<u32, _>::try_new(Count::EMPTY)?
        .try_allocate(())?
        .defaults();
    let empty = array::raw::Groups::new(rows);
    assert_eq!(empty.capacity(), Count::EMPTY);
    assert_eq!(empty.reserve(), None);
    assert_eq!(empty.try_restore(1), Err(1));
    Ok(())
}
