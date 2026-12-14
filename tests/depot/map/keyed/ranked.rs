use crate::common::depot::model::Random;
use std::rc::Rc;

use o3::depot::capacity::Full;
use o3::depot::map::{
    Entry, Plan,
    keyed::{
        Hashed, Key as _, Ranked, linked,
        linked::Link,
        pool::{self, Owner as _},
    },
};

type Table<V> = linked::Table<Ranked<u32, u64, V>, Box<[Option<Link>]>>;

fn hashed(key: u32) -> Hashed<u32> {
    Hashed {
        key,
        hash: u64::from(key % 5),
    }
}

fn table<V>(capacity: usize) -> Table<V> {
    linked::Table::try_new(Plan::new(capacity).expect("a small plan")).expect("a small table")
}

#[test]
fn ranked_matches_model() {
    let mut rng = Random::<u64, 13, 7, 17>::try_new(0x9E37_79B9_7F4A_7C15).expect("shifts");
    let mut table = table::<Rc<u32>>(24);
    let mut model = [None; 40];
    let mut least = None;
    let mut len = 0;
    for _ in 0..80_000 {
        let index = (rng.advance() % model.len() as u64) as usize;
        let key = index as u32;
        let rank = rng.advance() % 64;
        match rng.advance() % 7 {
            0 | 1 => match table.entry(hashed(key)) {
                Ok(Entry::Occupied(found)) => {
                    assert_eq!(model[index], Some((*found.get().rank(), found.slot())));
                }
                Ok(Entry::Vacant(place)) => {
                    let slot = place.slot();
                    assert_eq!(place.insert((rank, Rc::new(key))).slot(), slot);
                    assert!(model[index].replace((rank, slot)).is_none());
                }
                Err(Full) => {
                    assert_eq!(len, 24);
                    assert!(model[index].is_none());
                }
            },
            2 => {
                let gone = table.occupied(hashed(key)).map(|found| {
                    let (stored, rank, value) = found.into_inner().into_parts();
                    assert_eq!((stored, *value), (key, key));
                    rank
                });
                assert_eq!(gone, model[index].take().map(|row| row.0));
            }
            3 => {
                if let Some(mut found) = table.occupied(hashed(key)) {
                    let (previous, slot) = model[index].as_mut().expect("listed");
                    found.set(rank);
                    assert_eq!(found.slot(), *slot);
                    *previous = rank;
                }
            }
            4 => {
                if let Some((rank, slot)) = model[index].take() {
                    let node = table.held(slot).expect("listed").into_inner();
                    assert_eq!(*node.rank(), rank);
                }
            }
            5 => {
                if model[index].is_none()
                    && let Some(top) = table.peek_mut()
                {
                    let node = hashed(key).make((rank, Rc::new(key)));
                    let (old, was, value) = top.replace(node).into_parts();
                    assert_eq!(*value, old);
                    assert_eq!(Some(was), least);
                    let (previous, slot) = model[old as usize].take().expect("replaced");
                    assert_eq!(previous, was);
                    model[index] = Some((rank, slot));
                }
            }
            _ => {
                let top = table.peek_mut().map(|top| {
                    let (key, rank, value) = top.into_inner().into_parts();
                    assert_eq!(*value, key);
                    assert_eq!(model[key as usize].take().map(|row| row.0), Some(rank));
                    rank
                });
                assert_eq!(top, least);
            }
        }
        len = 0;
        least = None;
        for (index, &row) in model.iter().enumerate() {
            if let Some((rank, slot)) = row {
                let key = index as u32;
                len += 1;
                least = Some(rank.min(least.unwrap_or(rank)));
                assert_eq!(table.held(slot).map(|held| *held.get().key()), Some(key));
                assert_eq!(table.get(hashed(key)).map(|node| *node.rank()), Some(rank));
            }
        }
        assert_eq!(table.peek().map(|node| *node.rank()), least);
        assert_eq!(table.pool().len(), len);
        assert_eq!(table.pool().is_empty(), len == 0);
    }
}

type Held<'a> = pool::Held<'a, linked::Table<Ranked<u32, u64, Rc<u32>>, Box<[Option<Link>]>>>;

#[test]
fn ranked_drops_live_nodes() {
    let value = Rc::new(7u32);
    let mut table = table::<Rc<u32>>(4);
    let mut first = None;
    for key in 0..4 {
        match table.entry(hashed(key)) {
            Ok(Entry::Vacant(place)) => {
                let slot = place.insert((u64::from(9 - key), Rc::clone(&value))).slot();
                first.get_or_insert(slot);
            }
            Ok(Entry::Occupied(_)) | Err(Full) => unreachable!("vacant"),
        }
    }
    assert!(matches!(table.entry(hashed(9)), Err(Full)));
    assert_eq!(Rc::strong_count(&value), 5);
    let slot = first.expect("four inserts");
    assert!(table.held(slot).map(Held::into_inner).is_some());
    assert!(table.held(slot).is_none());
    assert_eq!(Rc::strong_count(&value), 4);
    assert_eq!(table.peek().map(|node| *node.rank()), Some(6));
    drop(table);
    assert_eq!(Rc::strong_count(&value), 1);
}

#[test]
fn ranked_zero_capacity() {
    let mut table = table::<()>(0);
    let key = hashed(1);
    assert!(table.occupied(key).is_none());
    assert_eq!((key.key, table.entry(key).err()), (1, Some(Full)));
    assert!(table.peek().is_none());
    assert!(table.peek_mut().is_none());
}

#[test]
fn equal_rank() {
    let mut table =
        linked::Table::<Ranked<u32, Rc<u64>, ()>, Box<[Option<Link>]>>::try_new(Plan::fixed::<1>())
            .expect("one row");
    let Ok(Entry::Vacant(place)) = table.entry(hashed(7)) else {
        unreachable!("vacant")
    };
    let old = Rc::new(5);
    let new = Rc::new(5);
    let mut row = place.insert((Rc::clone(&old), ()));
    let slot = row.slot();
    row.set(Rc::clone(&new));
    assert!(Rc::ptr_eq(row.get().rank(), &new));
    assert_eq!(Rc::strong_count(&old), 1);
    assert_eq!(row.slot(), slot);
}
