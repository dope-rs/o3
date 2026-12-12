use std::{cell, collections::HashMap, num::NonZero, rc::Rc};

use o3::base::cell::region;
use o3::depot::{
    arena::slab::{Lodged, Vacancy},
    capacity,
    map::{
        Entry, Plan,
        keyed::{
            Cell, Cells, Dense, Full, Key, Probe, Slab, inline, linked,
            pool::{Allot, Live, Lodger, Lodging, Loose, Planned, Pool, Room, Steady},
            spool::{
                Spool, Stamp, Tie, Tied,
                scope::{Lease, Scope},
            },
        },
    },
};

const LIMIT: usize = 6;
const AGES: u32 = 3;

type Links = Box<[Option<linked::Link>]>;
type Marked = Slab<Row, (), { u32::MAX }, false, u8>;
type Aging = Slab<Row, (), AGES>;
type Ageless = Slab<Row, (), 1, true>;
type Ties = [Option<Tie<Odd>>; 8];
type Spare = [Option<Tie<Odd>>; 16];

const _: () = assert!(size_of::<Live<Aging>>() == size_of::<u32>());
const _: () = assert!(size_of::<Option<Room<Ageless>>>() == size_of::<u32>());
const _: () = assert!(size_of::<Lodging<u8>>() == 2);
const _: () = assert!(size_of::<Marked>() == size_of::<Slab<Row>>());
const _: () = assert!(size_of::<Ageless>() == size_of::<Slab<Row>>());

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

#[derive(Debug, PartialEq, Eq)]
struct Row {
    id: u64,
    body: u64,
}

#[derive(Clone, Copy)]
struct Id(u64);

impl Cell for Row {
    fn home(&self) -> u64 {
        self.id % 5
    }
}

impl Probe<Row> for Id {
    fn hash(self) -> u64 {
        self.0 % 5
    }

    fn same(self, item: &Row) -> Option<&Row> {
        (item.id == self.0).then_some(item)
    }
}

impl Key<Row> for Id {
    type Rest = u64;

    fn make(self, rest: u64) -> Row {
        Row {
            id: self.0,
            body: rest,
        }
    }
}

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

impl Tied<Odd> for Row {
    fn stamp(&self) -> Odd {
        Odd(NonZero::new(self.id as u32).expect("odd"))
    }
}

impl Tied<Odd> for Tally {
    fn stamp(&self) -> Odd {
        Odd(NonZero::new(self.id as u32).expect("odd"))
    }
}

fn listed<P: Steady>(table: &Spool<P, Odd, Ties, Spare>, span: u32) -> usize {
    (0..span)
        .filter(|ordinal| table.slot(Odd::nth(*ordinal)).is_some())
        .count()
}

fn plan() -> Plan {
    Plan::new(LIMIT).expect("plan")
}

fn table<P: Planned<Record = Row>>() -> linked::Table<P, Links> {
    linked::Table::try_new(plan()).expect("memory")
}

fn open<P: Allot<Record = Row>>(
    table: &mut linked::Table<P, Links>,
    id: u64,
    body: u64,
) -> Result<Option<NonZero<u32>>, Full> {
    match table.entry(Id(id))? {
        Entry::Occupied(_) => Ok(None),
        Entry::Vacant(place) => {
            let slot = place.slot();
            let found = place.insert(body);
            assert_eq!(found.slot(), slot);
            Ok(Some(slot))
        }
    }
}

#[test]
fn parking_matches_model() {
    let mut table = table::<Marked>();
    let mut model: HashMap<u64, (u64, NonZero<u32>)> = HashMap::new();
    let mut parked: Vec<(NonZero<u32>, u64, u64, u8)> = Vec::new();
    let mut rng = Rng(11);
    for step in 0..60_000u64 {
        let id = rng.next() % 17;
        match rng.next() % 6 {
            0 | 1 => match open(&mut table, id, step) {
                Ok(Some(slot)) => assert_eq!(model.insert(id, (step, slot)), None),
                Ok(None) => assert!(model.contains_key(&id)),
                Err(Full) => assert_eq!(model.len() + parked.len(), LIMIT),
            },
            2 => {
                let gone = table.occupied(Id(id)).map(|found| found.into_inner().body);
                assert_eq!(gone, model.remove(&id).map(|pair| pair.0));
            }
            3 => {
                if let Some((body, slot)) = model.remove(&id) {
                    let gone = table.held(slot).map(|held| held.into_inner());
                    assert_eq!(gone, Some(Row { id, body }));
                    assert!(table.held(slot).is_none());
                    assert!(Loose::lodged(&mut table, slot).is_none());
                }
            }
            4 => {
                if let Some((body, slot)) = model.remove(&id) {
                    let mark = step as u8;
                    let loose = if step % 2 == 0 {
                        table.find(Id(id)).expect("listed").unlink(mark)
                    } else {
                        table.held(slot).expect("listed").unlink(mark)
                    };
                    assert_eq!((loose.get().body, loose.slot()), (body, slot));
                    assert!(table.held(slot).is_none());
                    assert!(table.get(Id(id)).is_none());
                    assert_eq!(table.pool().seen(slot), Lodging::Parked(mark));
                    parked.push((slot, id, body, mark));
                }
            }
            _ => {
                if let Some((slot, id, body, mark)) = parked.pop() {
                    let Some(Entry::Vacant((mut loose, seen))) = Loose::lodged(&mut table, slot) else {
                        panic!("a parked slot is loose");
                    };
                    assert_eq!(seen, mark);
                    assert_eq!(*loose.get(), Row { id, body });
                    loose.set(mark.wrapping_add(1));
                    assert!(matches!(
                        table.pool().rows().lodged(slot.get() - 1),
                        Some(Lodged::Parked(_, now)) if now == mark.wrapping_add(1)
                    ));
                    let Some(Entry::Vacant((loose, _))) = Loose::lodged(&mut table, slot) else {
                        panic!("a parked slot is loose");
                    };
                    if model.contains_key(&id) || step % 3 == 0 {
                        assert_eq!(loose.into_inner(), Row { id, body });
                        assert!(Loose::lodged(&mut table, slot).is_none());
                    } else {
                        let found = loose.link();
                        assert_eq!(found.slot(), slot);
                        assert_eq!(table.pool().seen(slot), Lodging::Listed);
                        model.insert(id, (body, slot));
                    }
                }
            }
        }
        let rows = table.pool().rows();
        assert_eq!(rows.len().get(), model.len() + parked.len());
        let wanted = model.get(&id).copied();
        assert_eq!(table.get(Id(id)).map(|row| row.body), wanted.map(|pair| pair.0));
        if let Some((body, slot)) = wanted {
            assert_eq!(table.held(slot).map(|held| held.get().body), Some(body));
        }
    }
}

struct Tally {
    id: u64,
    drops: Rc<cell::Cell<u32>>,
}

impl Drop for Tally {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}

impl Cell for Tally {
    fn home(&self) -> u64 {
        self.id % 5
    }
}

impl Probe<Tally> for Id {
    fn hash(self) -> u64 {
        self.0 % 5
    }

    fn same(self, item: &Tally) -> Option<&Tally> {
        (item.id == self.0).then_some(item)
    }
}

fn tallied<P: Planned<Record = Tally> + Allot>(
    drops: &Rc<cell::Cell<u32>>,
) -> linked::Table<P, Links> {
    let mut table: linked::Table<P, Links> = linked::Table::try_new(plan()).expect("memory");
    for id in 0..4u64 {
        let Ok(Entry::Vacant(place)) = table.entry(Id(id)) else {
            panic!("vacant");
        };
        let drops = drops.clone();
        place.bare().push(Tally { id, drops });
    }
    table
}

fn sheds<P: Planned<Record = Tally> + Allot>() {
    let drops = Rc::new(cell::Cell::new(0));
    let mut table = tallied::<P>(&drops);
    table.occupied(Id(0)).expect("listed").discard();
    assert_eq!(drops.get(), 1);
    assert!(table.get(Id(0)).is_none());
    let slot = table.occupied(Id(1)).expect("listed").slot();
    table.held(slot).expect("listed").discard();
    assert_eq!(drops.get(), 2);
    assert!(table.get(Id(1)).is_none());
    for id in 2..4u64 {
        let slot = table.occupied(Id(id)).expect("listed").slot();
        assert_eq!(table.held(slot).map(|held| held.get().id), Some(id));
    }
    drop(table);
    assert_eq!(drops.get(), 4);
}

#[test]
fn discard_drops_in_slot() {
    sheds::<Dense<Tally>>();
    sheds::<Slab<Tally>>();
    let drops = Rc::new(cell::Cell::new(0));
    let mut table = tallied::<Slab<Tally, (), { u32::MAX }, false, u8>>(&drops);
    let loose = table.find(Id(2)).expect("listed").unlink(9);
    let slot = loose.slot();
    loose.discard();
    assert_eq!(drops.get(), 1);
    assert!(Loose::lodged(&mut table, slot).is_none());
    let pool = Slab::<Tally, (), { u32::MAX }, false, u8>::try_new(plan()).expect("memory");
    let mut streams: Spool<_, Odd, Ties, Spare> =
        Spool::new(pool, Cells::new(), inline::Table::new());
    for (id, step) in [(Odd::nth(1), 2), (Odd::nth(2), 3)] {
        let Ok(Entry::Vacant(free)) = streams.entry(id) else {
            panic!("vacant");
        };
        let found = free.insert(Tally {
            id: u64::from(id.0.get()),
            drops: drops.clone(),
        });
        if step == 2 {
            found.discard();
        } else {
            found.unlink(4).discard();
        }
        assert_eq!(drops.get(), step);
        assert!(streams.get(id).is_none());
    }
    assert_eq!(listed(&streams, 3), 0);
    assert_eq!(streams.pool().rows().len().get(), 0);
}

#[test]
fn exact_reads_listed() {
    let drops = Rc::new(cell::Cell::new(0));
    let mut table = tallied::<Slab<Tally, (), { u32::MAX }, false, u8>>(&drops);
    let found = table.occupied(Id(3)).expect("listed");
    let (key, slot) = (found.key(), found.slot());
    let seen = Lodger::exact(table.pool(), key).expect("listed");
    assert_eq!((seen.slot(), seen.get().id, seen.key()), (slot, 3, key));
    let loose = table.held(slot).expect("listed").unlink(1);
    assert_eq!(loose.key(), key);
    assert!(Lodger::exact(table.pool(), key).is_none());
    let Some(Entry::Vacant((loose, 1))) = Loose::lodged(&mut table, slot) else {
        panic!("parked");
    };
    loose.link();
    assert!(Lodger::exact(table.pool(), key).is_some());
    table.held(slot).expect("listed").discard();
    assert!(Lodger::exact(table.pool(), key).is_none());
    assert_eq!(drops.get(), 1);
}

#[test]
fn generations_run_out() {
    let mut table = table::<Aging>();
    let mut lives = 0u32;
    let mut used = Vec::new();
    loop {
        match open(&mut table, 7, u64::from(lives)) {
            Ok(Some(slot)) => {
                lives += 1;
                used.push(slot);
                let gone = table.held(slot).expect("listed").into_inner();
                assert_eq!(gone.body, u64::from(lives - 1));
                assert_eq!(table.pool().seen(slot), Lodging::Absent);
            }
            Ok(None) => panic!("the key was removed"),
            Err(Full) => break,
        }
    }
    assert_eq!(lives, LIMIT as u32 * AGES);
    for slot in 1..=LIMIT as u32 {
        let slot = NonZero::new(slot).expect("one-based");
        assert_eq!(used.iter().filter(|seen| **seen == slot).count(), AGES as usize);
    }
    let rows = table.pool().rows();
    assert_eq!(rows.remaining(), capacity::Count::EMPTY);
    assert_eq!(rows.try_ready(), Err(Vacancy::IdentityExhausted));
    assert!(rows.next().is_none());
    assert!(table.get(Id(7)).is_none());
    assert_eq!(open(&mut table, 8, 0), Err(Full));
}

#[test]
fn ageless_never_retires() {
    let mut table = table::<Ageless>();
    let kept = open(&mut table, 1, 10).expect("room").expect("vacant");
    for round in 0..10_000u64 {
        let slot = open(&mut table, 2, round).expect("room").expect("vacant");
        assert_ne!(slot, kept);
        assert_eq!(table.occupied(Id(2)).map(|found| found.into_inner().body), Some(round));
        assert_eq!(table.pool().rows().remaining().get(), LIMIT);
    }
    for id in 2..2 + LIMIT as u64 - 1 {
        assert!(matches!(open(&mut table, id, id), Ok(Some(_))));
    }
    assert_eq!(open(&mut table, 99, 0), Err(Full));
    assert_eq!(table.pool().rows().try_ready(), Err(Vacancy::Full));
    assert_eq!(table.get(Id(1)).map(|row| row.body), Some(10));
    assert_eq!(table.pool().limit(), LIMIT);
}

#[test]
fn spool_over_slab() {
    let pool = Aging::try_new(plan()).expect("memory");
    let mut streams: Spool<Aging, Odd, Ties, Spare> =
        Spool::new(pool, Cells::new(), inline::Table::new());
    let mut model: HashMap<Odd, (NonZero<u32>, u64)> = HashMap::new();
    let mut rng = Rng(5);
    let mut opened = 0u32;
    for step in 0..2_000u64 {
        let id = Odd::nth(rng.next() as u32 % 24);
        match rng.next() % 4 {
            0 | 1 => match streams.entry(id) {
                Ok(Entry::Occupied(found)) => {
                    assert_eq!(Some(found.slot()), model.get(&id).map(|pair| pair.0));
                }
                Ok(Entry::Vacant(free)) => {
                    let slot = free.slot();
                    let found = free.insert(Row {
                        id: u64::from(id.0.get()),
                        body: step,
                    });
                    assert_eq!(found.slot(), slot);
                    assert!(model.insert(id, (slot, step)).is_none());
                    opened += 1;
                }
                Err(Full) => assert!(!model.contains_key(&id)),
            },
            2 => {
                let gone = streams.remove(id).map(|row| row.body);
                assert_eq!(gone, model.remove(&id).map(|pair| pair.1));
            }
            _ => {
                let gone = streams.occupied(id).map(|found| (found.slot(), found.into_inner().body));
                assert_eq!(gone, model.remove(&id));
            }
        }
        assert_eq!(listed(&streams, 24), model.len());
        assert_eq!(streams.pool().rows().len().get(), model.len());
        let wanted = model.get(&id).copied();
        assert_eq!(streams.get(id).map(|row| row.body), wanted.map(|pair| pair.1));
        if let Some((slot, body)) = wanted {
            assert_eq!(streams.held(slot).map(|held| held.get().body), Some(body));
        }
    }
    assert!(opened <= LIMIT as u32 * AGES);
    assert!(opened > LIMIT as u32 * (AGES - 1));
}

fn stage<'id>(
    scope: &mut Scope<'_, 'id, Aging, Odd, Ties, Spare>,
    id: Odd,
    body: u64,
) -> Lease<'id, Aging> {
    match scope.entry(id) {
        Ok(Entry::Vacant(free)) => {
            let row = Row {
                id: u64::from(id.0.get()),
                body,
            };
            free.insert(row).publish().0
        }
        _ => panic!("vacant"),
    }
}

#[test]
fn scope_exact_by_handle() {
    let pool = Aging::try_new(plan()).expect("memory");
    let mut streams: Spool<Aging, Odd, Ties, Spare> =
        Spool::new(pool, Cells::new(), inline::Table::new());
    let id = Odd::nth(4);
    let mut stale = Vec::new();
    for age in 0..AGES {
        let (key, slot) = region::Seed::scope(&mut streams, |seed, streams| {
            let mut scope = Scope::new(streams, seed);
            for (old, _) in &stale {
                assert!(scope.exact(*old).is_none());
            }
            let lease = stage(&mut scope, id, u64::from(age));
            let other = stage(&mut scope, Odd::nth(5), 50);
            let key = scope.key(&lease);
            assert_eq!(key.index() + 1, lease.slot().get());
            assert_ne!(scope.key(&other), key);
            let again = scope.exact(key).expect("the handle is current");
            assert_eq!(again.slot(), lease.slot());
            assert_eq!(scope.get(&again).body, u64::from(age));
            scope.get_mut(&again).body += 100;
            assert_eq!(scope.get(&lease).body, u64::from(age) + 100);
            (key, lease.slot())
        });
        for (old, place) in &stale {
            assert_eq!(*place, slot);
            assert_ne!(*old, key);
        }
        assert_eq!(streams.remove(Odd::nth(5)).map(|row| row.body), Some(50));
        assert_eq!(streams.remove(id).map(|row| row.body), Some(u64::from(age) + 100));
        stale.push((key, slot));
    }
    region::Seed::scope(&mut streams, |seed, streams| {
        let mut scope = Scope::new(streams, seed);
        for (old, _) in &stale {
            assert!(scope.exact(*old).is_none());
        }
        let lease = stage(&mut scope, id, 9);
        assert!(stale.iter().all(|(_, place)| *place != lease.slot()));
    });
    assert_eq!(streams.pool().rows().remaining().get(), LIMIT - 2);
}
