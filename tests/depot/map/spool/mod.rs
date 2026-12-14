mod wake;

use crate::common::depot::{
    map::{Odd, Stream},
    model::Lcg,
};
use std::{collections::VecDeque, num::NonZero};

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
type Marked = Slab<Stream, (), { u32::MAX }, false, u8>;

const _: () = assert!(size_of::<Option<Tie<Odd>>>() == 2 * size_of::<u32>());
const _: () = assert!(size_of::<Held<'static, Streams, false>>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<Option<Held<'static, Streams>>>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<Held<'static, Streams>>() == 2 * size_of::<usize>());
const _: () =
    assert!(size_of::<Vacant<'static, Marked, Odd, Ties, Spare>>() == 4 * size_of::<usize>());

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
            let found = vacant.insert(Stream { id, slot, body });
            assert_eq!(found.slot(), slot);
            assert_eq!(found.get().body, body);
            Ok(Some(slot))
        }
    }
}

#[test]
fn matches_model() {
    replay::<64, false>(7, 40_000);
    replay::<40, true>(11, 60_000);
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
    room.insert(Stream { id, slot, body: 29 });
    assert!(raw::Parked::from(&mut table).get_mut(slot).is_none());
    let mut owner = raw::Parked::from(table.occupied(id).expect("listed").unlink(7));
    let (row, mark) = owner.get_mut(slot).expect("parked");
    assert_eq!((row.into_inner().body, mark), (29, 7));
    assert!(owner.get_mut(slot).is_none());
}

fn replay<const N: usize, const PARK: bool>(seed: u64, steps: u64) {
    let mut table = streams();
    let mut model: [Option<(NonZero<u32>, u64)>; N] = [None; N];
    let mut listed = 0;
    let mut parked = VecDeque::with_capacity(if PARK { LIMIT as usize } else { 0 });
    let mut rng = Lcg::new(seed);
    for step in 0..steps {
        let ordinal = rng.upper() as u32 % N as u32;
        let id = Odd::nth(ordinal);
        let expected = &mut model[ordinal as usize];
        let action = rng.upper() % if PARK { 7 } else { 5 };
        match (PARK, action) {
            (_, 0 | 1) => match table.entry(id) {
                Ok(Entry::Occupied(found)) => {
                    assert_eq!(Some(found.slot()), expected.map(|(slot, _)| slot));
                }
                Ok(Entry::Vacant(free)) => {
                    let slot = free.slot();
                    assert_eq!(free.key(), id);
                    let found = free.insert(Stream {
                        id,
                        slot,
                        body: step,
                    });
                    assert_eq!((found.slot(), found.get().body), (slot, step));
                    assert_eq!(expected.replace((slot, step)), None);
                    listed += 1;
                }
                Err(Full) => {
                    assert!(expected.is_none());
                    assert_eq!(listed + parked.len(), LIMIT as usize);
                }
            },
            (false, 2 | 3) | (true, 2) => {
                let row = if !PARK && action == 2 {
                    table.remove(id)
                } else {
                    table.occupied(id).map(|found| {
                        let slot = found.slot();
                        let row = found.into_inner();
                        assert_eq!(row.slot, slot);
                        row
                    })
                };
                listed -= usize::from(expected.is_some());
                assert_eq!(row.map(|row| (row.slot, row.body)), expected.take());
            }
            (false, 4) | (true, 3) => {
                if let Some((slot, body)) = expected {
                    let mut found = table.occupied(id).expect("listed");
                    assert_eq!((found.slot(), found.get().body), (*slot, *body));
                    found.get_mut().body = step;
                    assert_eq!(found.get().body, step);
                    *body = step;
                } else if !PARK {
                    assert!(table.occupied(id).is_none());
                }
            }
            (true, 4 | 5) => {
                if let Some((slot, body)) = expected.take() {
                    listed -= 1;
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
                    parked.push_back((slot, id, body, mark));
                }
            }
            (true, 6) => {
                if let Some((slot, id, body, mark)) = parked.pop_back() {
                    let Some(Entry::Vacant((mut loose, seen))) = Sight::lodged(&mut table, slot)
                    else {
                        panic!("a parked slot is loose");
                    };
                    assert_eq!(seen, mark);
                    assert_eq!(*loose.get(), Stream { id, slot, body });
                    loose.get_mut().body += 1;
                    let mark = mark.wrapping_add(1);
                    loose.set(mark);
                    assert_eq!(table.pool().seen(slot), Lodging::Parked(mark));
                    let Some(Entry::Vacant((loose, _))) = Sight::lodged(&mut table, slot) else {
                        panic!("a parked slot is loose");
                    };
                    if step % 3 == 0 {
                        parked.push_front((slot, id, body + 1, mark));
                    } else {
                        assert_eq!(loose.into_inner().body, body + 1);
                        assert!(Sight::lodged(&mut table, slot).is_none());
                    }
                }
            }
            _ => unreachable!("action"),
        }
        let others = (0..ordinal).chain(ordinal + 1..N as u32);
        assert_eq!(
            Odd::listed(&table, others) + usize::from(expected.is_some()),
            listed
        );
        assert_eq!(table.pool().rows().len().get(), listed + parked.len());
        assert_eq!(table.get(id).map(|row| (row.slot, row.body)), *expected);
        if let Some((slot, body)) = *expected {
            let held = table.held(slot).expect("listed");
            assert_eq!((held.get().id, held.get().body), (id, body));
            if !PARK {
                continue;
            }
            let key = held.key();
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
    assert_eq!(Odd::listed(&table, 0..64), 0);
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
    assert_eq!(Odd::listed(&table, 0..64), 0);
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
    assert_eq!(Odd::listed(&table, 0..64), LIMIT as usize);
}

#[test]
fn cut_seated() {
    let first = Odd::nth(1);
    let second = Odd::nth(1 + FRONT as u32);
    for discard in [false, true] {
        let mut table = streams();
        let kept = open(&mut table, first, 7).expect("room").expect("vacant");
        let Ok(Entry::Vacant(vacant)) = table.entry(second) else {
            panic!("vacant")
        };
        let slot = vacant.slot();
        vacant.insert(Stream {
            id: first,
            slot,
            body: 9,
        });
        if discard {
            table.held(kept).expect("front").get_mut().id = second;
            table.held(kept).expect("front").discard();
            assert!(table.get(first).is_none());
            assert!(table.held(kept).is_none());
            assert_eq!(table.occupied(second).map(|row| row.slot()), Some(slot));
            assert_eq!(table.get(second).map(|row| row.body), Some(9));
            table.held(slot).expect("listed").discard();
        } else {
            assert_eq!(table.get(second).map(|row| row.id), Some(first));
            assert_eq!(table.held(slot).expect("listed").into_inner().body, 9);
            assert_eq!(table.occupied(first).map(|row| row.slot()), Some(kept));
            assert_eq!(table.get(first).map(|row| row.body), Some(7));
        }
        assert!(table.get(second).is_none());
        assert!(table.held(slot).is_none());
    }
}

/// Every listed row owns exactly one tie: its key names its seat, the seat names
/// that same key, and a removal leaves neither side behind.
#[test]
fn tie_by_slot() {
    let mut table = streams();
    let mut model = [None; 64];
    let mut rng = Lcg::new(23);
    for step in 0..512u64 {
        let index = rng.upper() as usize % model.len();
        let id = Odd::nth(index as u32);
        if rng.upper().is_multiple_of(3) {
            let row = table.remove(id);
            assert_eq!(
                row.map(|row| (row.id, row.slot, row.body)),
                model[index].take()
            );
        } else if let Ok(Entry::Vacant(vacant)) = table.entry(id) {
            let slot = vacant.slot();
            vacant.insert(Stream {
                id,
                slot,
                body: step,
            });
            assert!(model[index].replace((id, slot, step)).is_none());
        }
        let mut listed = 0;
        for (index, expected) in model.iter().enumerate() {
            let key = Odd::nth(index as u32);
            assert_eq!(table.get(key).is_some(), expected.is_some());
            if let Some((_, slot, _)) = expected {
                assert_eq!(table.occupied(key).map(|row| row.slot()), Some(*slot));
                listed += 1;
            }
        }
        let mut seated = 0;
        for at in 1..=LIMIT {
            let slot = NonZero::new(at).expect("a nonzero slot");
            if let Some(held) = table.held(slot) {
                seated += 1;
                let row = held.get();
                assert_eq!(
                    model[(row.id.0.get() >> 1) as usize],
                    Some((row.id, slot, row.body))
                );
            }
        }
        assert_eq!(seated, listed, "every listed row is seated once");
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
