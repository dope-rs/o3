mod wake;

use crate::common::depot::{map::Odd, model::Lcg};
use std::{collections::BTreeMap, num::NonZero};

use o3::depot::{
    capacity::Full,
    map::{
        Entry, Plan,
        keyed::{
            Cells, Slab, inline,
            pool::{Held, Lodging, Owner as _, Planned, Pool, Sight},
            raw,
            spool::{Spool, Tie, Vacant},
        },
    },
};

const FRONT: usize = 8;
const REST: usize = 32;
const LIMIT: u32 = 12;

type Ties = [Option<Tie<Odd>>; FRONT];
type Spare = [Option<Tie<Odd>>; REST];
type Streams = Spool<Marked, Odd, Ties, Spare>;
type Marked = Slab<Row, (), { u32::MAX }, false, u8>;

const _: () = assert!(size_of::<Option<Tie<Odd>>>() == 2 * size_of::<u32>());
const _: () = assert!(size_of::<Held<'static, Streams, false>>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<Option<Held<'static, Streams>>>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<Held<'static, Streams>>() == 2 * size_of::<usize>());
const _: () =
    assert!(size_of::<Vacant<'static, Marked, Odd, Ties, Spare>>() == 4 * size_of::<usize>());

#[derive(Debug, PartialEq, Eq)]
struct Row {
    id: Odd,
    slot: NonZero<u32>,
    body: u64,
}

fn streams() -> Streams {
    let pool = Marked::try_new(Plan::new(LIMIT as usize).expect("plan")).expect("memory");
    Spool::new(pool, Cells::new(), inline::Table::new())
}

fn open(table: &mut Streams, id: Odd, body: u64) -> Result<Option<NonZero<u32>>, Full> {
    match table.entry(id)? {
        Entry::Occupied(_) => Ok(None),
        Entry::Vacant(vacant) => {
            assert_eq!(vacant.key(), id);
            let slot = vacant.slot();
            let found = vacant.insert(Row { id, slot, body });
            assert_eq!(found.slot(), slot);
            assert_eq!(found.get().body, body);
            Ok(Some(slot))
        }
    }
}

#[test]
fn matches_model() {
    let mut table = streams();
    let mut model = BTreeMap::<Odd, (NonZero<u32>, u64)>::new();
    let mut rng = Lcg::new(7);
    for step in 0..40_000u64 {
        let id = Odd::nth(rng.upper() as u32 % 64);
        match rng.upper() % 5 {
            0 | 1 => match open(&mut table, id, step) {
                Ok(Some(slot)) => assert!(model.insert(id, (slot, step)).is_none()),
                Ok(None) => assert!(model.contains_key(&id)),
                Err(Full) => {
                    assert!(!model.contains_key(&id));
                    assert_eq!(model.len(), LIMIT as usize);
                }
            },
            2 => {
                let row = table.remove(id);
                assert_eq!(row.map(|row| (row.slot, row.body)), model.remove(&id));
            }
            3 => {
                let found = table.occupied(id).map(|found| {
                    let slot = found.slot();
                    let row = found.into_inner();
                    assert_eq!(row.slot, slot);
                    (slot, row.body)
                });
                assert_eq!(found, model.remove(&id));
            }
            _ => {
                if let Some(mut held) = table.occupied(id) {
                    held.get_mut().body = step;
                    model.get_mut(&id).expect("model").1 = step;
                }
            }
        }
        assert_eq!(Odd::listed(&table, 64), model.len());
        assert_eq!(table.pool().rows().len().get(), model.len());
        let wanted = model.get(&id).copied();
        assert_eq!(table.get(id).map(|row| (row.slot, row.body)), wanted);
        if let Some((slot, body)) = wanted {
            let held = table
                .held(slot)
                .map(|held| (held.get().id, held.get().body));
            assert_eq!(held, Some((id, body)));
        }
    }
}

#[test]
fn resumes_parked_row() {
    let pool = Marked::try_new(Plan::new(1).expect("plan")).expect("memory");
    let mut table: Streams = Spool::new(pool, Cells::new(), inline::Table::new());
    let id = Odd::nth(1);
    let Ok(Entry::Vacant(room)) = table.entry(id) else {
        unreachable!("room")
    };
    let slot = room.slot();
    room.insert(Row { id, slot, body: 29 });
    assert!(raw::Parked::from(&mut table).get_mut(slot).is_none());
    let mut owner = raw::Parked::from(table.occupied(id).expect("listed").unlink(7));
    let (row, mark) = owner.get_mut(slot).expect("parked");
    assert_eq!((row.into_inner().body, mark), (29, 7));
    assert!(owner.get_mut(slot).is_none());
}

#[test]
fn parking_matches_model() {
    let mut table = streams();
    let mut model = BTreeMap::<Odd, (NonZero<u32>, u64)>::new();
    let mut parked: Vec<(NonZero<u32>, Odd, u64, u8)> = Vec::new();
    let mut rng = Lcg::new(11);
    for step in 0..60_000u64 {
        let id = Odd::nth(rng.upper() as u32 % 40);
        match rng.upper() % 7 {
            0 | 1 => match table.entry(id) {
                Ok(Entry::Occupied(found)) => {
                    assert_eq!(Some(found.slot()), model.get(&id).map(|pair| pair.0));
                }
                Ok(Entry::Vacant(free)) => {
                    let slot = free.slot();
                    let body = step;
                    assert_eq!(free.insert(Row { id, slot, body }).slot(), slot);
                    assert!(model.insert(id, (slot, body)).is_none());
                }
                Err(Full) => {
                    assert!(!model.contains_key(&id));
                    assert_eq!(model.len() + parked.len(), LIMIT as usize);
                }
            },
            2 => {
                let gone = table.occupied(id).map(|found| found.into_inner().body);
                assert_eq!(gone, model.remove(&id).map(|pair| pair.1));
            }
            3 => {
                if let Some((slot, body)) = model.get_mut(&id) {
                    let mut found = table.occupied(id).expect("listed");
                    assert_eq!((found.slot(), found.get().body), (*slot, *body));
                    found.get_mut().body = step;
                    assert_eq!(found.get().body, step);
                    *body = step;
                }
            }
            4 | 5 => {
                if let Some((slot, body)) = model.remove(&id) {
                    let mark = step as u8;
                    let found = table.occupied(id).expect("listed");
                    let key = found.key();
                    let loose = found.unlink(mark);
                    assert_eq!(
                        (loose.get().id, loose.get().body, loose.slot()),
                        (id, body, slot)
                    );
                    assert!(table.held(slot).is_none());
                    assert!(table.get(id).is_none());
                    assert!(Sight::exact(&mut table, key).is_none());
                    assert_eq!(table.pool().seen(slot), Lodging::Parked(mark));
                    let Some(Entry::Vacant((loose, seen))) = Sight::found(&mut table, key) else {
                        panic!("a parked handle is loose");
                    };
                    assert_eq!((loose.slot(), loose.get().id, seen), (slot, id, mark));
                    parked.push((slot, id, body, mark));
                }
            }
            _ => {
                if let Some((slot, id, body, mark)) = parked.pop() {
                    let Some(Entry::Vacant((mut loose, seen))) = Sight::lodged(&mut table, slot)
                    else {
                        panic!("a parked slot is loose");
                    };
                    assert_eq!(seen, mark);
                    assert_eq!(*loose.get(), Row { id, slot, body });
                    loose.get_mut().body += 1;
                    loose.set(mark.wrapping_add(1));
                    assert_eq!(
                        table.pool().seen(slot),
                        Lodging::Parked(mark.wrapping_add(1))
                    );
                    let Some(Entry::Vacant((loose, _))) = Sight::lodged(&mut table, slot) else {
                        panic!("a parked slot is loose");
                    };
                    if step % 3 == 0 {
                        parked.insert(0, (slot, id, body + 1, mark.wrapping_add(1)));
                    } else {
                        assert_eq!(loose.into_inner().body, body + 1);
                        assert!(Sight::lodged(&mut table, slot).is_none());
                    }
                }
            }
        }
        assert_eq!(Odd::listed(&table, 40), model.len());
        assert_eq!(table.pool().rows().len().get(), model.len() + parked.len());
        let wanted = model.get(&id).copied();
        assert_eq!(table.get(id).map(|row| (row.slot, row.body)), wanted);
        if let Some((slot, body)) = wanted {
            let held = table.held(slot).expect("listed");
            let key = held.key();
            assert_eq!((held.get().id, held.get().body), (id, body));
            let Some(Entry::Occupied(held)) = Sight::lodged(&mut table, slot) else {
                panic!("a listed slot is held");
            };
            assert_eq!(held.detach().body, body);
            let exact = Sight::exact(&mut table, key).expect("the handle is current");
            assert_eq!((exact.slot(), exact.get().id), (slot, id));
            let Some(Entry::Occupied(held)) = Sight::found(&mut table, key) else {
                panic!("a listed handle is held");
            };
            assert_eq!((held.slot(), held.get().id), (slot, id));
        }
    }
}

#[test]
fn collision_keeps_resident() {
    let mut table = streams();
    let old = Odd::nth(3);
    let new = Odd::nth(3 + FRONT as u32);
    let first = open(&mut table, old, 1).expect("room").expect("vacant");
    let second = open(&mut table, new, 2).expect("room").expect("vacant");
    assert_ne!(first, second);
    assert_eq!(table.get(old).map(|row| row.body), Some(1));
    assert_eq!(table.get(new).map(|row| row.body), Some(2));
    assert_eq!(table.remove(old).map(|row| row.body), Some(1));
    assert_eq!(table.get(new).map(|row| row.body), Some(2));
    assert!(table.held(first).is_none());
    assert_eq!(table.remove(new).map(|row| row.body), Some(2));
    assert_eq!(Odd::listed(&table, 64), 0);
    assert_eq!(table.pool().rows().len().get(), 0);
}

#[test]
fn vacancy_drop_is_inert() {
    let mut table = streams();
    let id = Odd::nth(5);
    let slot = match table.entry(id) {
        Ok(Entry::Vacant(vacant)) => vacant.slot(),
        _ => panic!("vacant"),
    };
    assert_eq!(Odd::listed(&table, 64), 0);
    assert_eq!(table.pool().rows().len().get(), 0);
    assert_eq!(table.get(id), None);
    assert_eq!(open(&mut table, id, 9), Ok(Some(slot)));
}

#[test]
fn full_pool_refuses() {
    let mut table = streams();
    for ordinal in 0..LIMIT {
        assert!(matches!(
            open(&mut table, Odd::nth(ordinal), 0),
            Ok(Some(_))
        ));
    }
    assert_eq!(open(&mut table, Odd::nth(LIMIT), 0), Err(Full));
    assert_eq!(open(&mut table, Odd::nth(0), 0), Ok(None));
    assert_eq!(Odd::listed(&table, 64), LIMIT as usize);
}

fn seat_spill(table: &mut Streams) -> (Odd, Odd, NonZero<u32>, NonZero<u32>) {
    let first = Odd::nth(1);
    let second = Odd::nth(1 + FRONT as u32);
    let kept = open(table, first, 7).expect("room").expect("vacant");
    let Ok(Entry::Vacant(vacant)) = table.entry(second) else {
        panic!("vacant")
    };
    let slot = vacant.slot();
    vacant.insert(Row {
        id: first,
        slot,
        body: 9,
    });
    (first, second, kept, slot)
}

#[test]
fn cut_seated() {
    let mut table = streams();
    let (first, second, kept, slot) = seat_spill(&mut table);
    assert_eq!(table.get(second).map(|row| row.id), Some(first));
    assert_eq!(table.held(slot).expect("listed").into_inner().body, 9);
    assert_eq!(table.occupied(first).map(|row| row.slot()), Some(kept));
    assert!(table.get(second).is_none());
    assert!(table.held(slot).is_none());
    assert_eq!(table.get(first).map(|row| row.body), Some(7));
}

#[test]
fn cut_seated_discard() {
    let mut table = streams();
    let (first, second, kept, slot) = seat_spill(&mut table);
    table.held(kept).expect("front").get_mut().id = second;
    table.held(kept).expect("front").discard();
    assert!(table.get(first).is_none());
    assert!(table.held(kept).is_none());
    assert_eq!(table.occupied(second).map(|row| row.slot()), Some(slot));
    assert_eq!(table.get(second).map(|row| row.body), Some(9));
    table.held(slot).expect("listed").discard();
    assert!(table.get(second).is_none());
    assert!(table.held(slot).is_none());
}

/// Every listed row owns exactly one tie: its key names its seat, the seat names
/// that same key, and a removal leaves neither side behind.
#[test]
fn tie_by_slot() {
    let mut table = streams();
    let mut model = BTreeMap::<Odd, (NonZero<u32>, u64)>::new();
    let mut rng = Lcg::new(23);
    for step in 0..512u64 {
        let id = Odd::nth(rng.upper() as u32 % 64);
        if rng.upper().is_multiple_of(3) {
            let row = table.remove(id);
            assert_eq!(row.map(|row| (row.slot, row.body)), model.remove(&id));
        } else if let Ok(Entry::Vacant(vacant)) = table.entry(id) {
            let slot = vacant.slot();
            vacant.insert(Row {
                id,
                slot,
                body: step,
            });
            assert!(model.insert(id, (slot, step)).is_none());
        }
        for (&key, &(slot, _)) in &model {
            assert_eq!(table.occupied(key).map(|row| row.slot()), Some(slot));
        }
        let mut seated = 0;
        for at in 1..=LIMIT {
            let slot = NonZero::new(at).expect("a nonzero slot");
            if let Some(held) = table.held(slot) {
                seated += 1;
                let row = held.get();
                assert_eq!(
                    model.get(&row.id),
                    Some(&(slot, row.body)),
                    "the seat names one key"
                );
            }
        }
        assert_eq!(seated, model.len(), "every listed row is seated once");
        for key in 0..64 {
            let key = Odd::nth(key);
            assert_eq!(table.get(key).is_some(), model.contains_key(&key));
        }
    }
    for key in 0..64 {
        let _ = table.remove(Odd::nth(key));
    }
    for at in 1..=LIMIT {
        assert!(
            table
                .held(NonZero::new(at).expect("a nonzero slot"))
                .is_none()
        );
    }
    for key in 0..64 {
        assert!(table.get(Odd::nth(key)).is_none());
    }
}
