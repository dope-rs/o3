use std::{collections::HashMap, convert::Infallible, num::NonZero};

use o3::{
    base::cell::region,
    depot::{
        index::Initialized,
        map::{
            Entry, Plan,
            keyed::{
                Cells, Full, Slab, inline,
                pool::{Allot, Gone, Held, Live, Lodging, Loose, Planned, Pool, Room, Steady},
                spool::{
                    Spool, Stamp, Tie, Tied, Vacant,
                    scope::{Fresh, Lease, Retire, Scope},
                },
            },
        },
        raw::Proof,
    },
};

const FRONT: usize = 8;
const REST: usize = 32;
const LIMIT: u32 = 12;

type Ties = [Option<Tie<Odd>>; FRONT];
type Spare = [Option<Tie<Odd>>; REST];
type Streams = Spool<Slots, Odd, Ties, Spare>;
type Marked = Slab<Row, (), { u32::MAX }, false, u8>;
type Parks = Spool<Marked, Odd, Ties, Spare>;

const _: () = assert!(size_of::<Option<Tie<Odd>>>() == 2 * size_of::<u32>());
const _: () = assert!(size_of::<Loose<'static, Parks>>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<Option<Held<'static, Parks>>>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<Held<'static, Streams>>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<Scope<'static, 'static, Slots, Odd, Ties, Spare>>() == size_of::<usize>());
const _: () = assert!(size_of::<Retire<'static, 'static, Slots, Odd, Ties, Spare>>() == size_of::<usize>());
const _: () = assert!(size_of::<Option<Lease<'static, Slots>>>() == size_of::<u32>());
const _: () = assert!(size_of::<Option<Fresh<'static, Slots>>>() == size_of::<u32>());
const _: () = assert!(size_of::<Vacant<'static, Slots, Odd, Ties, Spare>>() == 4 * size_of::<usize>());

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Odd(NonZero<u32>);

impl Odd {
    fn nth(ordinal: u32) -> Self {
        Self(NonZero::new(2 * ordinal + 1).expect("odd"))
    }
}

impl Stamp for Odd {
    fn ordinal(self) -> u64 {
        u64::from(self.0.get() >> 1)
    }

    fn hash(self) -> u64 {
        u64::from(self.0.get()).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Row {
    id: Odd,
    slot: NonZero<u32>,
    body: u64,
}

struct Slots {
    rows: Vec<Option<Row>>,
    free: Vec<u32>,
}

impl Slots {
    fn new() -> Self {
        Self {
            rows: (0..LIMIT).map(|_| None).collect(),
            free: (0..LIMIT).rev().collect(),
        }
    }

    fn held(&self) -> usize {
        self.rows.iter().flatten().count()
    }
}

impl Allot for Slots {
    fn room(&self) -> Option<NonZero<u32>> {
        NonZero::new(self.free.last()? + 1)
    }
}

impl Pool for Slots {
    type Record = Row;
    type Mark = Infallible;

    fn limit(&self) -> usize {
        self.rows.len()
    }

    fn fill(&mut self, room: Room<Self>, record: Row) {
        assert_eq!(self.free.pop().map(|at| at + 1), Some(room.slot().get()));
        assert!(
            self.rows[room.slot().get() as usize - 1]
                .replace(record)
                .is_none()
        );
    }

    fn live(&self, slot: Live<Self>) -> &Row {
        self.rows[slot.slot().get() as usize - 1]
            .as_ref()
            .expect("a live token names a filled row")
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut Row {
        self.rows[slot.slot().get() as usize - 1]
            .as_mut()
            .expect("a live token names a filled row")
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        let at = slot.slot().get() - 1;
        self.free.push(at);
        Gone {
            record: self.rows[at as usize]
                .take()
                .expect("a live token names a filled row"),
            moved: None,
        }
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging {
        match self.rows.get(slot.get() as usize - 1) {
            Some(Some(_)) => Lodging::Listed,
            Some(None) | None => Lodging::Absent,
        }
    }
}

impl Steady for Slots {}

impl Tied<Odd> for Row {
    fn stamp(&self) -> Odd {
        self.id
    }
}

fn listed<P: Steady>(table: &Spool<P, Odd, Ties, Spare>, span: u32) -> usize {
    (0..span)
        .filter(|ordinal| table.slot(Odd::nth(*ordinal)).is_some())
        .count()
}

fn streams() -> Streams {
    Spool::new(Slots::new(), Cells::new(), inline::Table::new())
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

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[test]
fn matches_model() {
    let mut table = streams();
    let mut model = HashMap::<Odd, (NonZero<u32>, u64)>::new();
    let mut rng = Rng(7);
    for step in 0..40_000u64 {
        let id = Odd::nth(rng.next() as u32 % 64);
        match rng.next() % 5 {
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
                if let Some(row) = table.get_mut(id) {
                    row.body = step;
                    model.get_mut(&id).expect("model").1 = step;
                }
            }
        }
        assert_eq!(listed(&table, 64), model.len());
        assert_eq!(table.pool().held(), model.len());
        let wanted = model.get(&id).copied();
        assert_eq!(table.get(id).map(|row| (row.slot, row.body)), wanted);
        assert_eq!(table.slot(id), wanted.map(|(slot, _)| slot));
        if let Some((slot, body)) = wanted {
            let held = table.held(slot).map(|held| (held.get().id, held.get().body));
            assert_eq!(held, Some((id, body)));
        }
    }
}

#[test]
fn parking_matches_model() {
    let pool = Marked::try_new(Plan::new(LIMIT as usize).expect("plan")).expect("memory");
    let mut table: Parks = Spool::new(pool, Cells::new(), inline::Table::new());
    let mut model = HashMap::<Odd, (NonZero<u32>, u64)>::new();
    let mut parked: Vec<(NonZero<u32>, Odd, u64, u8)> = Vec::new();
    let mut rng = Rng(11);
    for step in 0..60_000u64 {
        let id = Odd::nth(rng.next() as u32 % 40);
        match rng.next() % 7 {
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
                    let key = found.key();
                    assert_eq!((found.slot(), found.get().body, found.key()), (*slot, *body, key));
                    found.get_mut().body = step;
                    assert_eq!(found.get().body, step);
                    *body = step;
                }
            }
            4 | 5 => {
                if let Some((slot, body)) = model.remove(&id) {
                    let mark = step as u8;
                    let key = table.found(id).expect("listed").0;
                    let loose = table.occupied(id).expect("listed").unlink(mark);
                    assert_eq!((loose.get().id, loose.get().body, loose.slot()), (id, body, slot));
                    assert!(table.held(slot).is_none());
                    assert!(table.get(id).is_none());
                    assert!(Held::exact(&mut table, key).is_none());
                    assert_eq!(table.pool().seen(slot), Lodging::Parked(mark));
                    let Some(Entry::Vacant((loose, seen))) = Loose::found(&mut table, key) else {
                        panic!("a parked handle is loose");
                    };
                    assert_eq!((loose.slot(), loose.get().id, seen), (slot, id, mark));
                    parked.push((slot, id, body, mark));
                }
            }
            _ => {
                if let Some((slot, id, body, mark)) = parked.pop() {
                    let Some(Entry::Vacant((mut loose, seen))) = Loose::lodged(&mut table, slot) else {
                        panic!("a parked slot is loose");
                    };
                    assert_eq!(seen, mark);
                    assert_eq!(*loose.get(), Row { id, slot, body });
                    loose.get_mut().body += 1;
                    loose.set(mark.wrapping_add(1));
                    assert_eq!(table.pool().seen(slot), Lodging::Parked(mark.wrapping_add(1)));
                    let Some(Entry::Vacant((loose, _))) = Loose::lodged(&mut table, slot) else {
                        panic!("a parked slot is loose");
                    };
                    if step % 3 == 0 {
                        parked.insert(0, (slot, id, body + 1, mark.wrapping_add(1)));
                    } else {
                        assert_eq!(loose.into_inner().body, body + 1);
                        assert!(Loose::lodged(&mut table, slot).is_none());
                    }
                }
            }
        }
        assert_eq!(listed(&table, 40), model.len());
        assert_eq!(table.pool().rows().len().get(), model.len() + parked.len());
        let wanted = model.get(&id).copied();
        assert_eq!(table.get(id).map(|row| (row.slot, row.body)), wanted);
        assert_eq!(table.found(id).map(|pair| pair.1.body), wanted.map(|pair| pair.1));
        if let Some((slot, body)) = wanted {
            let key = table.found(id).expect("listed").0;
            let held = table.held(slot).expect("listed");
            assert_eq!((held.get().id, held.get().body, held.key()), (id, body, key));
            let Some(Entry::Occupied(held)) = Loose::lodged(&mut table, slot) else {
                panic!("a listed slot is held");
            };
            assert_eq!(held.detach().body, body);
            let exact = Held::exact(&mut table, key).expect("the handle is current");
            assert_eq!((exact.slot(), exact.get().id), (slot, id));
            let Some(Entry::Occupied(held)) = Loose::found(&mut table, key) else {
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
    assert_eq!(listed(&table, 64), 0);
    assert_eq!(table.pool().held(), 0);
}

#[test]
fn vacancy_drop_is_inert() {
    let mut table = streams();
    let id = Odd::nth(5);
    let slot = match table.entry(id) {
        Ok(Entry::Vacant(vacant)) => vacant.slot(),
        _ => panic!("vacant"),
    };
    assert_eq!(listed(&table, 64), 0);
    assert_eq!(table.pool().held(), 0);
    assert_eq!(table.get(id), None);
    assert_eq!(open(&mut table, id, 9), Ok(Some(slot)));
}

#[test]
fn full_pool_refuses() {
    let mut table = streams();
    for ordinal in 0..LIMIT {
        assert!(matches!(open(&mut table, Odd::nth(ordinal), 0), Ok(Some(_))));
    }
    assert_eq!(open(&mut table, Odd::nth(LIMIT), 0), Err(Full));
    assert_eq!(open(&mut table, Odd::nth(0), 0), Ok(None));
    assert_eq!(listed(&table, 64), LIMIT as usize);
}

#[test]
fn proof_reaches_slot() {
    let mut table = streams();
    let near = open(&mut table, Odd::nth(1), 10).expect("room").expect("vacant");
    let far = open(&mut table, Odd::nth(2), 20).expect("room").expect("vacant");
    let live = unsafe { Proof::<_, Initialized<()>>::new((&mut table, near)) };
    let mut held = Held::from_live(live);
    assert_eq!(held.slot(), near);
    held.get_mut().body += 1;
    assert_eq!(held.get().body, 11);
    let peer = unsafe { Proof::<_, Initialized<()>>::new((&held, far)) };
    assert_eq!(Held::project(peer).body, 20);
    held.detach().body += 1;
    let found = table.occupied(Odd::nth(2)).expect("listed");
    let peer = unsafe { Proof::<_, Initialized<()>>::new((&found, near)) };
    assert_eq!(Held::project(peer).body, 12);
    assert_eq!(found.detach().body, 20);
}

fn stage<'id>(
    scope: &mut Scope<'_, 'id, Slots, Odd, Ties, Spare>,
    id: Odd,
    body: u64,
) -> (Lease<'id, Slots>, Fresh<'id, Slots>) {
    match scope.entry(id) {
        Ok(Entry::Vacant(vacant)) => {
            assert_eq!(vacant.key(), id);
            let slot = vacant.slot();
            let mut staged = vacant.insert(Row { id, slot, body });
            staged.get_mut().body += 1;
            assert_eq!(staged.get().body, body + 1);
            staged.publish()
        }
        _ => panic!("vacant"),
    }
}

#[test]
fn scope_then_retire() {
    let mut table = streams();
    let resident = Odd::nth(1);
    let collider = Odd::nth(1 + FRONT as u32);
    let first = open(&mut table, resident, 1).expect("room").expect("vacant");
    let kept = region::Seed::scope(&mut table, |seed, table| {
        let mut scope = Scope::new(table, seed);
        let old = scope.find(resident).expect("listed");
        assert_eq!(old.slot(), first);
        scope.get_mut(&old).body = 5;
        assert_eq!(scope.get(&old).body, 5);
        assert!(matches!(scope.entry(resident), Ok(Entry::Occupied(_))));
        assert!(scope.find(Odd::nth(2)).is_none());
        match scope.entry(Odd::nth(2)) {
            Ok(Entry::Vacant(vacant)) => {
                let slot = vacant.slot();
                let row = Row {
                    id: Odd::nth(2),
                    slot,
                    body: 2,
                };
                assert_eq!(vacant.insert(row).into_inner().body, 2);
            }
            _ => panic!("vacant"),
        }
        assert!(scope.find(Odd::nth(2)).is_none());
        match scope.entry(Odd::nth(2)) {
            Ok(Entry::Vacant(vacant)) => {
                let slot = vacant.slot();
                let row = Row {
                    id: Odd::nth(2),
                    slot,
                    body: 2,
                };
                vacant.insert(row).discard();
            }
            _ => panic!("vacant"),
        }
        assert!(scope.find(Odd::nth(2)).is_none());
        let (near, front) = stage(&mut scope, Odd::nth(3), 30);
        let (far, spare) = stage(&mut scope, collider, 40);
        scope.get_mut(&near).body += 10;
        assert_eq!(scope.get(&far).body, 41);
        let mut retire = scope.retire();
        let found = retire.occupied(spare);
        assert_eq!(found.get().id, collider);
        assert_eq!(found.into_inner().body, 41);
        let found = retire.occupied(front);
        assert_eq!(found.get().body, 41);
        found.slot()
    });
    assert_eq!(listed(&table, 64), 2);
    assert_eq!(table.pool().held(), 2);
    assert_eq!(table.get(collider), None);
    assert_eq!(table.get(resident).map(|row| row.body), Some(5));
    assert_eq!(table.held(kept).map(|held| held.get().id), Some(Odd::nth(3)));
}
