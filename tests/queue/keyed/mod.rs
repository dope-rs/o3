mod resident;

use crate::common::depot::queue::keyed::{Selected, Slots};
use o3::depot::capacity::Count;

#[test]
fn requeues_and_unlinks() {
    let mut slots = Slots::try_occupied(Count::new(3)).expect("three slots");
    let cursor = slots.front().expect("first member");
    assert_eq!(cursor.key(), Slots::initial(0));
    cursor.move_to_back().move_to_back();
    for (index, next) in [(1, Some(2)), (2, Some(0)), (0, None)] {
        let cursor = slots.front().expect("rotated front");
        assert_eq!(cursor.key(), Slots::initial(index));
        assert_eq!(
            cursor.successor().map(|live| live.into_inner().1.raw()),
            next
        );
        cursor.remove().release();
    }
    assert!(slots.front().is_none());
}

#[test]
fn transfers_between_roots() {
    for size in 1..=4 {
        let mut slots = Slots::try_occupied(Count::new(size)).expect("slots");
        let mut cursor = slots.front().expect("first member");
        for _ in 0..4096 {
            cursor = Selected::transfer(cursor);
            assert_eq!(cursor.key(), Slots::initial(0));
            cursor = Selected::transfer(cursor);
        }
        cursor.remove().push::<false>().remove().push::<true>();
        for index in 0..size {
            let cursor = slots.front().expect("retained member");
            assert_eq!(cursor.key(), Slots::initial(index));
            cursor.remove().release();
        }
        assert!(slots.is_empty());
    }
}
