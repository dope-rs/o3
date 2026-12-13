pub mod common;

use std::{cell::Cell, num::NonZero};

use common::{Counted, depot::map::Aligned};
use o3::depot::heap::packed::{Counts, Error, Plan};

#[test]
fn rejects_packed_layout() {
    let count = 1usize << 30;
    assert!(matches!(
        Plan::<()>::try_new(count),
        Err(Error::Plane { offset, capacity, width: 4 })
            if capacity == count && offset == count.checked_mul(4).unwrap_or(0)
    ));
    if usize::BITS > u32::BITS {
        assert!(matches!(
            Plan::<()>::try_new(usize::MAX),
            Err(Error::Capacity(error)) if error.requested() == usize::MAX
        ));
        assert!(matches!(
            Plan::<()>::try_new(1 << 26),
            Err(Error::Length { len }) if len as u64 == (60 + 2 * 4) << 26
        ));
    }
    let mut empty = Plan::<Aligned>::try_new(0)
        .expect("empty plan")
        .allocate(())
        .expect("header");
    assert!(empty.vacant(Aligned(0)).is_none());
    assert!(empty.pop(Aligned(0)).is_none());
}

#[test]
fn repairs_packed_ranks() {
    let drops = Cell::new(Some(0));
    let mut store = Plan::<Aligned, _>::try_new(3)
        .expect("three sections")
        .allocate(Counted(&drops))
        .expect("padded seats and planes");
    assert!(store.vacant(Aligned(3)).is_some());
    for (key, rank, required) in [(0, 7, 8), (1, 2, 10), (2, 11, 12)] {
        let free = store.vacant(Aligned(key)).expect("new key");
        let index = free.insert::<true>(rank, NonZero::new(required).expect("positive"), Some(0));
        assert_eq!(u64::from(index), key);
    }
    assert!(store.vacant(Aligned(3)).is_none());
    assert_eq!(store.minimum(), Some(2));
    store.cancel(Aligned(1));
    assert!(store.deferred(1, 1).is_none());
    assert!(store.deferred(3, 1).is_none());
    assert_eq!(store.minimum(), Some(7));

    let free = store.vacant(Aligned(3)).expect("recycled section");
    assert!(matches!(free.counts(), Counts::Idle(2)));
    let reused = free.insert::<false>(1, NonZero::new(9).expect("positive"), Some(0));
    assert_eq!(reused, 1);
    assert_eq!(store.minimum(), Some(1));
    assert!(store.deferred(reused, 1).is_none());
    assert!(store.pop(Aligned(3)).is_none());
    store.deferred(reused, 3).expect("pending").publish();
    assert!(store.deferred(reused, 3).is_none());
    let (required, rows) = store.pop(Aligned(3)).expect("published");
    assert_eq!(required, 9);
    rows.advance(0, required);
    assert_eq!(store.minimum(), Some(7));

    let idle = store.vacant(Aligned(0)).expect("released key");
    assert!(matches!(idle.counts(), Counts::Idle(1)));
    let next = store.vacant(Aligned(2)).expect("append");
    let pending = next.insert::<false>(3, NonZero::new(10).expect("positive"), Some(9));
    assert_eq!(store.pop(Aligned(0)).expect("survivor").0, 8);
    let linked = store.vacant(Aligned(2)).expect("same key");
    assert!(matches!(linked.counts(), Counts::Linked(n) if n.get() == 2));
    let other = store.vacant(Aligned(1)).expect("distinct key");
    assert!(matches!(other.counts(), Counts::Idle(1)));
    store.rows().advance(9, 12);
    let free = store.vacant(Aligned(2)).expect("released queue");
    assert!(matches!(free.counts(), Counts::Idle(0)));
    free.insert::<false>(1, NonZero::<u64>::MAX, Some(12));
    assert_eq!(store.pop(Aligned(2)).expect("oldest").0, 12);
    assert!(store.pop(Aligned(2)).is_none());
    store.rows().advance(12, u64::MAX);
    let last = store.vacant(Aligned(2)).expect("upper bucket");
    assert!(matches!(last.counts(), Counts::Idle(0)));
    last.insert::<true>(0, NonZero::<u64>::MIN, None);
    assert_eq!(store.minimum(), Some(0));
    store.cancel(Aligned(2));
    assert!(store.deferred(pending, 2).is_none());
    assert_eq!(store.minimum(), None);
    drop(store);
    assert_eq!(drops.get(), Some(1));
}
