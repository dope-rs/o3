pub mod common;

use std::{mem, rc::Rc};

use common::depot::queue::indexed::slab::{Domain, READY, WAITING};
use o3::depot::queue::{group::capacity::Count, indexed::slab, tagged};

type Rows<T, const MAX: u32 = { u32::MAX }> = slab::Slab<T, (), MAX, tagged::raw::Hook, 2>;

#[test]
fn transfer_fifo() {
    let count = Count::try_from(2).expect("capacity");
    let mut entries = Rows::<u8, 1>::try_group(count).expect("entries");
    let first = Domain::enqueue(&mut entries, READY, 1).expect("first");
    let second = Domain::enqueue(&mut entries, WAITING, 2).expect("second");
    entries.try_entry(first).expect("member").move_back(WAITING);
    assert!(entries.front_pair(READY).is_none());
    assert_eq!(entries.front_pair(WAITING), Some((second, &2)));
    assert_eq!(entries.try_entry(first).map(|entry| *entry.as_ref()), Ok(1));
    entries
        .try_entry(second)
        .expect("member")
        .move_back(WAITING);
    assert_eq!(entries.front_pair(WAITING), Some((first, &1)));
    for expected in [first, second] {
        let ((), entry) = entries.select([(WAITING, ())]).expect("front");
        assert_eq!(entry.key(), expected);
        entry.remove();
    }
    assert!(entries.is_empty());
}

#[test]
fn drain_takes_lane() {
    let probe = Rc::new(0);
    let count = Count::try_from(4).expect("capacity");
    let mut entries = Rows::<Rc<u8>>::try_group(count).expect("rows");
    let keys = [READY, WAITING, READY, READY]
        .map(|lane| Domain::enqueue(&mut entries, lane, Rc::clone(&probe)).expect("slot"));
    let mut drain = entries.drain(READY);
    let first = drain.next_entry().expect("first row").into_inner();
    assert_eq!(Rc::strong_count(&probe), 5);
    drop(first);
    drop(drain.next_entry().expect("second row"));
    assert_eq!(Rc::strong_count(&probe), 3);
    drop(drain);
    assert_eq!(Rc::strong_count(&probe), 2);
    assert_eq!((entries.len(), entries.available()), (1, 3));
    assert!(entries.front_pair(READY).is_none());
    assert_eq!(
        entries.front_pair(WAITING).map(|(key, _)| key),
        Some(keys[1])
    );
    for key in [keys[0], keys[2], keys[3]] {
        assert!(matches!(
            entries.try_entry(key),
            Err(slab::Error::Free { .. })
        ));
    }
    assert!(entries.drain(READY).next_entry().is_none());
    for _ in 0..3 {
        Domain::enqueue(&mut entries, READY, Rc::clone(&probe)).expect("reused slot");
    }
    assert!(entries.is_full());
    drop(entries);
    assert_eq!(Rc::strong_count(&probe), 1);
}

#[test]
fn leaked_drain_is_sound() {
    let count = Count::try_from(12).expect("capacity");
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2], [1, 2, 0]] {
        let probe = Rc::new(0);
        let mut entries = Rows::<Rc<u8>>::try_group(count).expect("rows");
        let keys = [(); 4]
            .map(|()| Domain::enqueue(&mut entries, WAITING, Rc::clone(&probe)).expect("slot"));
        let mut drain = entries.drain(WAITING);
        drop(drain.next_entry().expect("first row"));
        mem::forget(drain);
        assert_eq!(Rc::strong_count(&probe), 4);
        assert_eq!((entries.len(), entries.available()), (3, 9));
        assert!(entries.front_pair(WAITING).is_none());
        for position in order {
            Domain::enqueue(&mut entries, WAITING, Rc::clone(&probe)).expect("slot");
            let orphan = entries.try_entry(keys[position + 1]).expect("orphan row");
            drop(orphan.remove());
            assert_eq!(Rc::strong_count(&probe), 1 + entries.len());
            Domain::enqueue(&mut entries, WAITING, Rc::clone(&probe)).expect("slot");
            if let Some(((), entry)) = entries.select([(WAITING, ())]) {
                entry.move_back(READY);
            }
            assert_eq!(Rc::strong_count(&probe), 1 + entries.len());
            assert_eq!(entries.len() + entries.available(), 12);
        }
        for lane in [WAITING, READY] {
            let mut drain = entries.drain(lane);
            while let Some(row) = drain.next_entry() {
                drop(row.into_inner());
            }
        }
        assert_eq!(Rc::strong_count(&probe), 1 + entries.len());
        drop(entries);
        assert_eq!(Rc::strong_count(&probe), 1);
    }
}
