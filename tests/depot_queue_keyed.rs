pub mod common;

use common::depot::queue::keyed::{Error, Slots};
use o3::depot::{self, capacity::Count, queue::indexed::keyed, raw::KeySource as _};

#[test]
fn requeues_and_unlinks() {
    let mut slots = Slots::try_occupied(Count::new(4)).expect("four fixture slots");

    slots
        .try_seed::<false>(0..3)
        .expect("seed cursor must be vacant");
    assert!(matches!(
        slots.try_seed::<true>([1]),
        Err(Error::Linked(key))
            if key == Slots::initial(1)
    ));
    assert!(slots.queues::<true>().fifo().is_empty());

    let cursor =
        (keyed::Slot::front(slots.queues::<false>())).expect("the three-member queue has a front");
    assert!((cursor.key()) == (Slots::initial(0)));
    let cursor = cursor.move_to_back();
    cursor.move_to_back();
    let mut cursor =
        (keyed::Slot::front(slots.queues::<false>())).expect("requeue retains its members");
    for index in [1, 2] {
        assert!((cursor.key()) == (Slots::initial(index)));
        let result = cursor.advance();
        let live = result
            .map_err(|cursor| cursor.key().index())
            .expect("cursor must have a successor");
        let (selected, index) = live.into_inner();
        // SAFETY: advance returned the current member and its live successor.
        let slot = keyed::Slot::from_source(unsafe { depot::raw::Proof::new(selected) });
        let owner = slot.remove().release().into_inner();
        // SAFETY: removing that member preserves the successor in this same FIFO.
        let next = depot::raw::KeyPlane::select(unsafe { depot::raw::Proof::new((owner, index)) });
        cursor = keyed::Slot::from_source(unsafe { depot::raw::Proof::new(next) });
    }
    assert!((cursor.key()) == (Slots::initial(0)));
    let tail = cursor
        .advance()
        .err()
        .expect("a tail returns its original removal capability");
    tail.remove().release();
    assert!(slots.queues::<false>().fifo().is_empty());
}

#[test]
fn preserves_failed_state() {
    let mut slots = Slots::try_occupied(Count::new(3)).expect("three fixture slots");
    slots
        .try_seed::<false>(0..3)
        .expect("seed cursor must be vacant");
    let cursor =
        (keyed::Slot::front(slots.queues::<false>())).expect("the initialized queue has a front");
    let cursor = keyed::Slot::try_vacant(cursor.release())
        .err()
        .expect("a member rejects insertion and returns its membership");
    assert!((cursor.key()) == (Slots::initial(0)));
    let vacant = keyed::Slot::try_new(cursor.remove().release())
        .err()
        .expect("a detached slot rejects removal and returns its vacancy");
    let cursor = vacant.push::<false>();
    assert!((cursor.key()) == (Slots::initial(0)));
    cursor.remove().push::<true>();
    for index in 0..3 {
        let cursor = (keyed::Slot::front(slots.queues::<false>()))
            .expect("the next fixture member must remain linked");
        assert!((cursor.key()) == (Slots::initial(index)));
        cursor.remove().release();
    }
    assert!(slots.queues::<false>().fifo().is_empty());
}

#[test]
fn transfers_between_roots() {
    for size in 1..=4 {
        let mut slots = Slots::try_occupied(Count::new(size as u32)).expect("fixture slots");
        slots
            .try_seed::<false>(0..size)
            .expect("seed cursor must be vacant");
        let mut cursor =
            (keyed::Slot::front(slots.queues::<false>())).expect("every fixture has a member");
        for _ in 0..4096 {
            cursor = cursor.transfer();
            assert!((cursor.key()) == (Slots::initial(0)));
            cursor = cursor.transfer();
        }
        cursor.remove().push::<true>();
        assert!(slots.queues::<true>().fifo().is_empty());
        for index in 0..size {
            let cursor = (keyed::Slot::front(slots.queues::<false>()))
                .expect("the next fixture member must remain linked");
            assert!((cursor.key()) == (Slots::initial(index as u32)));
            cursor.remove().release();
        }
        assert!(slots.queues::<false>().fifo().is_empty());
    }
}

#[test]
fn traverses_projection() {
    for size in 0..=4 {
        let mut slots = Slots::try_occupied(Count::new(size as u32)).expect("fixture slots");
        slots
            .try_seed::<false>((0..size).rev())
            .expect("seed cursor must be vacant");
        let source = slots.queues::<false>();
        let mut next = if size == 0 {
            keyed::Fifo::first(source)
        } else {
            // SAFETY: seeding linked at least one initialized slot in this retained source.
            Some(keyed::Fifo::front(unsafe {
                depot::raw::Proof::new(source)
            }))
        };
        for index in (0..size).rev() {
            let live = (next).expect("owned traversal must retain every member");
            // SAFETY: Queues shares only stable slot metadata; the projection grants no mutation.
            assert!(
                (unsafe { live.as_ref() }.into().key) == (Slots::initial(index as u32))
            );
            next = keyed::Iter::successor(live);
        }
        assert!(next.is_none());
        let last = keyed::Fifo::last(slots.queues::<false>()).map(|live| {
            let selected = depot::raw::KeyPlane::select(live);
            depot::raw::KeyOwner::parts(&selected).0
        });
        assert!(last == (size != 0).then(|| Slots::initial(0)));
        let mut entries = keyed::Iter::<_, (), false>::new(slots.queues::<false>());
        for index in (0..size).rev() {
            let live = (entries.next_entry()).expect("every linked slot must be yielded");
            let node = live.into();
            assert!((node.key) == (Slots::initial(index as u32)));
        }
        assert!(entries.next_entry().is_none());
        assert!(entries.next_entry().is_none());
        let mut entries = keyed::Iter::<_, (), true>::new(slots.queues::<false>());
        for index in 0..size {
            let live = (entries.next_entry()).expect("reverse traversal must retain every member");
            let node = live.into();
            assert!((node.key) == (Slots::initial(index as u32)));
        }
        assert!(entries.next_entry().is_none());
        assert!(entries.next_entry().is_none());
    }
}

#[test]
fn appends_whole_chains() {
    for left in 0..=4 {
        for right in 0..=4 {
            let mut slots =
                Slots::try_occupied(Count::new((left + right) as u32)).expect("fixture slots");
            slots
                .try_seed::<true>(0..left)
                .expect("seed cursor must be vacant");
            slots
                .try_seed::<false>(left..left + right)
                .expect("seed cursor must be vacant");
            keyed::Fifo::append(slots.queues::<false>());
            assert!(slots.queues::<false>().fifo().is_empty());
            for index in 0..left + right {
                let cursor = (keyed::Slot::front(slots.queues::<true>()))
                    .expect("both chains retain all members");
                assert!((cursor.key()) == (Slots::initial(index as u32)));
                cursor.remove().release();
            }
            assert!(slots.queues::<true>().fifo().is_empty());
        }
    }
}
