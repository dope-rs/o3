pub mod common;

use std::{
    collections::{BTreeSet, HashMap},
    num::NonZero,
    rc::Rc,
};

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

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn hashed(key: u32) -> Hashed<u32> {
    Hashed {
        key,
        hash: u64::from(key % 5),
    }
}

fn table<V>(capacity: usize) -> Table<V> {
    linked::Table::try_new(Plan::new(capacity).expect("a small plan")).expect("a small table")
}

struct Model {
    ranks: HashMap<u32, u64>,
    order: BTreeSet<(u64, u32)>,
    slots: HashMap<u32, NonZero<u32>>,
}

impl Model {
    fn insert(&mut self, key: u32, rank: u64) {
        assert_eq!(self.ranks.insert(key, rank), None);
        assert!(self.order.insert((rank, key)));
    }

    fn remove(&mut self, key: u32) -> Option<u64> {
        let rank = self.ranks.remove(&key)?;
        assert!(self.order.remove(&(rank, key)));
        self.slots.remove(&key);
        Some(rank)
    }

    fn least(&self) -> Option<u64> {
        self.order.first().map(|pair| pair.0)
    }
}

#[test]
fn ranked_matches_model() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut table = table::<Rc<u32>>(24);
    let mut model = Model {
        ranks: HashMap::new(),
        order: BTreeSet::new(),
        slots: HashMap::new(),
    };
    let cases = common::Cases::try_read().expect("O3_TEST_CASES");
    for _ in 0..cases.limit(80_000) {
        let key = (rng.next() % 40) as u32;
        let rank = rng.next() % 64;
        match rng.next() % 8 {
            0 | 1 => match table.entry(hashed(key)) {
                Ok(Entry::Occupied(found)) => {
                    assert_eq!(model.ranks.get(&key), Some(found.get().rank()));
                    assert_eq!(model.slots.get(&key), Some(&found.slot()));
                }
                Ok(Entry::Vacant(place)) => {
                    let slot = place.slot();
                    assert_eq!(place.insert((rank, Rc::new(key))).slot(), slot);
                    model.insert(key, rank);
                    model.slots.insert(key, slot);
                }
                Err(Full) => {
                    assert_eq!(model.ranks.len(), 24);
                    assert!(!model.ranks.contains_key(&key));
                }
            },
            2 => {
                let gone = table.occupied(hashed(key)).map(|found| {
                    let (stored, rank, value) = found.into_inner().into_parts();
                    assert_eq!((stored, *value), (key, key));
                    rank
                });
                assert_eq!(gone, model.remove(key));
            }
            3 => {
                if let Some(mut found) = table.occupied(hashed(key)) {
                    found.set(rank);
                    model.remove(key);
                    model.insert(key, rank);
                    model.slots.insert(key, found.slot());
                }
            }
            4 => {
                let slot = model.slots.get(&key).copied();
                if let Some(mut held) = slot.and_then(|slot| table.held(slot)) {
                    assert_eq!(*held.get().key(), key);
                    held.set(rank);
                    model.remove(key);
                    model.insert(key, rank);
                    model.slots.insert(key, held.slot());
                }
            }
            5 => {
                let slot = model.slots.get(&key).copied();
                let gone = slot.and_then(|slot| table.held(slot)).map(Held::into_inner);
                assert_eq!(gone.map(|node| *node.rank()), model.remove(key));
            }
            6 => {
                let least = model.least();
                if !model.ranks.contains_key(&key)
                    && let Some(top) = table.peek_mut()
                {
                    let slot = top.slot();
                    let node = hashed(key).make((rank, Rc::new(key)));
                    let (old, was, value) = top.replace(node).into_parts();
                    assert_eq!(*value, old);
                    assert_eq!(Some(was), least);
                    assert_eq!(model.remove(old), Some(was));
                    model.insert(key, rank);
                    model.slots.insert(key, slot);
                }
            }
            _ => {
                let least = model.least();
                let top = table.peek_mut().map(|top| {
                    let (key, rank, value) = top.into_inner().into_parts();
                    assert_eq!(*value, key);
                    assert_eq!(model.remove(key), Some(rank));
                    rank
                });
                assert_eq!(top, least);
            }
        }
        assert_eq!(table.peek().map(|node| *node.rank()), model.least());
        assert_eq!(table.pool().len(), model.ranks.len());
        assert_eq!(table.pool().is_empty(), model.ranks.is_empty());
        for (key, slot) in &model.slots {
            assert_eq!(table.held(*slot).map(|held| *held.get().key()), Some(*key));
            assert_eq!(
                table.get(hashed(*key)).map(|node| node.rank()),
                model.ranks.get(key)
            );
        }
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
