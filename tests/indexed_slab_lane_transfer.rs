use std::{mem, rc::Rc};

use o3::depot::{
    array::Index,
    queue::{group::capacity, indexed::slab, tagged},
};

#[test]
fn transfer_fifo() {
    let source = Index::at::<0>();
    let target = Index::at::<1>();
    let mut entries = slab::Slab::<u8, (), 1, tagged::raw::Hook, 2, _>::try_from(
        capacity::Count::<2>::try_from(2).expect("capacity"),
    )
    .expect("entries");
    let first = entries
        .vacant()
        .expect("slot")
        .select(source)
        .insert(1)
        .key();
    let second = entries
        .vacant()
        .expect("slot")
        .select(target)
        .insert(2)
        .key();
    entries.try_entry(first).expect("member").move_back(target);
    assert!(entries.front_pair(source).is_none());
    assert_eq!(entries.front_pair(target), Some((second, &2)));
    assert_eq!(entries.try_entry(first).map(|entry| *entry.as_ref()), Ok(1));
    entries.try_entry(second).expect("member").move_back(target);
    assert_eq!(entries.front_pair(target), Some((first, &1)));
    for expected in [first, second] {
        let ((), entry) = entries.select([(target, ())]).expect("front");
        assert_eq!(entry.key(), expected);
        entry.remove();
    }
    assert!(entries.is_empty());
}

type Rows = slab::Slab<Rc<u8>, (), { u32::MAX }, tagged::raw::Hook, 2, capacity::Count<2>>;

fn rows(count: usize) -> Rows {
    slab::Slab::try_from(capacity::Count::<2>::try_from(count).expect("capacity")).expect("rows")
}

#[test]
fn drain_takes_lane() {
    let source = Index::at::<0>();
    let other = Index::at::<1>();
    let probe = Rc::new(0);
    let mut entries = rows(4);
    let keys = [source, other, source, source].map(|lane| {
        let value = Rc::clone(&probe);
        entries.vacant().expect("slot").select(lane).insert(value).key()
    });
    let mut drain = entries.drain(source);
    let first = drain.next_entry().expect("first row").into_inner();
    assert_eq!(Rc::strong_count(&probe), 5);
    drop(first);
    drop(drain.next_entry().expect("second row"));
    assert_eq!(Rc::strong_count(&probe), 3);
    drop(drain);
    assert_eq!(Rc::strong_count(&probe), 2);
    assert_eq!((entries.len(), entries.available()), (1, 3));
    assert!(entries.front_pair(source).is_none());
    assert_eq!(entries.front_pair(other).map(|(key, _)| key), Some(keys[1]));
    for key in [keys[0], keys[2], keys[3]] {
        assert!(matches!(
            entries.try_entry(key),
            Err(slab::Error::Free { .. })
        ));
    }
    assert!(entries.drain(source).next_entry().is_none());
    for _ in 0..3 {
        let value = Rc::clone(&probe);
        let _ = entries.vacant().expect("reused slot").select(source).insert(value);
    }
    assert!(entries.is_full());
    drop(entries);
    assert_eq!(Rc::strong_count(&probe), 1);
}

#[test]
fn leaked_drain_is_sound() {
    let lane = Index::at::<1>();
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2], [1, 2, 0]] {
        let probe = Rc::new(0);
        let mut entries = rows(12);
        let keys = [(); 4].map(|()| {
            let value = Rc::clone(&probe);
            entries.vacant().expect("slot").select(lane).insert(value).key()
        });
        let mut drain = entries.drain(lane);
        drop(drain.next_entry().expect("first row"));
        mem::forget(drain);
        assert_eq!(Rc::strong_count(&probe), 4);
        assert_eq!((entries.len(), entries.available()), (3, 9));
        assert!(entries.front_pair(lane).is_none());
        for position in order {
            let value = Rc::clone(&probe);
            let _ = entries.vacant().expect("slot").select(lane).insert(value);
            let orphan = entries.try_entry(keys[position + 1]).expect("orphan row");
            drop(orphan.remove());
            assert_eq!(Rc::strong_count(&probe), 1 + entries.len());
            let value = Rc::clone(&probe);
            let _ = entries.vacant().expect("slot").select(lane).insert(value);
            if let Some(((), entry)) = entries.select([(lane, ())]) {
                entry.move_back(Index::at::<0>());
            }
            assert_eq!(Rc::strong_count(&probe), 1 + entries.len());
            assert_eq!(entries.len() + entries.available(), 12);
        }
        for lane in [lane, Index::at::<0>()] {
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
