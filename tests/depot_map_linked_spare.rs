use std::{collections::HashMap, convert::Infallible, num::NonZero, rc::Rc};

use o3::base::cell::region;
use o3::depot::{
    self,
    arena::slab::key,
    index::Initialized,
    map::{
        Entry, Plan,
        keyed::{
            Bonded, Cell, Cells, Dense, Fixed, Full, Key, Probe, Slab, linked,
            pool::{self, Gone, Handled, Live, Lodging, Named, Outside, Permit, Pool, Room, Split},
        },
    },
};

type Links = Box<[Option<linked::Link>]>;
type Owed<'id> = Bonded<Peer, region::Identity<'id>>;

const _: () = assert!(size_of::<Permit<Owed<'static>>>() == 0);
const _: () = assert!(size_of::<Owed<'static>>() == size_of::<Dense<Peer>>() + size_of::<usize>());
const _: () =
    assert!(size_of::<linked::Spare<'static, Owed<'static>, Links>>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<linked::Spare<'static, Rows, Links>>() == 2 * size_of::<usize>());
const _: () = assert!(size_of::<Result<Entry<(), ()>, Outside>>() == 1);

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

#[derive(Clone, Copy)]
struct Id(u64);

struct Peer {
    id: u64,
    body: u64,
}

impl Cell for Peer {
    fn home(&self) -> u64 {
        self.id % 5
    }
}

impl Probe<Peer> for Id {
    fn hash(self) -> u64 {
        self.0 % 5
    }

    fn same(self, peer: &Peer) -> Option<&Peer> {
        (peer.id == self.0).then_some(peer)
    }
}

impl Key<Peer> for Id {
    type Rest = u64;

    fn make(self, rest: u64) -> Peer {
        Peer {
            id: self.0,
            body: rest,
        }
    }
}

struct Rows {
    rows: Vec<Option<Peer>>,
    sides: Vec<u32>,
}

impl Split for Rows {
    type Side<'a> = &'a mut u32;

    fn split(&mut self, slot: Live<Self>) -> (&mut Peer, &mut u32) {
        let at = slot.slot().get() as usize - 1;
        let peer = self.rows[at]
            .as_mut()
            .expect("a live token names a filled row");
        (peer, &mut self.sides[at])
    }
}

impl Rows {
    fn row(&self, slot: NonZero<u32>) -> Option<&Option<Peer>> {
        self.rows.get(slot.get() as usize - 1)
    }
}

impl Pool for Rows {
    type Record = Peer;
    type Mark = Infallible;

    fn limit(&self) -> usize {
        self.rows.len()
    }

    fn fill(&mut self, room: Room<Self>, record: Peer) {
        assert!(
            self.rows[room.slot().get() as usize - 1]
                .replace(record)
                .is_none()
        );
    }

    fn live(&self, slot: Live<Self>) -> &Peer {
        self.rows[slot.slot().get() as usize - 1]
            .as_ref()
            .expect("a live token names a filled row")
    }

    fn live_mut(&mut self, slot: Live<Self>) -> &mut Peer {
        self.rows[slot.slot().get() as usize - 1]
            .as_mut()
            .expect("a live token names a filled row")
    }

    fn take(&mut self, slot: Live<Self>) -> Gone<Self> {
        Gone {
            record: self.rows[slot.slot().get() as usize - 1]
                .take()
                .expect("a live token names a filled row"),
            moved: None,
        }
    }

    fn seen(&self, slot: NonZero<u32>) -> Lodging {
        match self.row(slot) {
            Some(Some(_)) => Lodging::Listed,
            Some(None) | None => Lodging::Absent,
        }
    }
}

impl Named for Rows {
    fn named(&self, slot: NonZero<u32>) -> Result<Entry<(), ()>, Outside> {
        match self.row(slot) {
            Some(Some(_)) => Ok(Entry::Occupied(())),
            Some(None) => Ok(Entry::Vacant(())),
            None => Err(Outside),
        }
    }
}

fn plan(capacity: usize) -> Plan {
    Plan::new(capacity).expect("a small capacity is in the map domain")
}

#[test]
fn permits_hold_their_rooms() {
    region::Seed::scope(&mut (), |seed, _| {
        let plain = linked::Table::<Dense<Peer>, Links>::try_new(plan(9))
            .expect("a small table allocates");
        let mut table = Bonded::bond(plain, seed.token());
        let limit = table.pool().limit();
        let mut rng = Rng(41);
        let mut model: HashMap<u64, u64> = HashMap::new();
        let mut held = Vec::new();
        for step in 0..80_000u64 {
            let id = rng.next() % 23;
            match rng.next() % 6 {
                0 => match table.spare() {
                    Some(spare) => held.push(spare.reserve()),
                    None => assert_eq!(model.len() + held.len(), limit),
                },
                1 | 2 => {
                    if let Some(permit) = held.pop() {
                        match linked::Spare::under(&mut table, permit).entry(Id(id)) {
                            Entry::Occupied(mut found) => {
                                assert_eq!(model.insert(id, step), Some(found.get().body));
                                found.get_mut().body = step;
                            }
                            Entry::Vacant(place) => {
                                let slot = place.slot();
                                assert_eq!(place.insert(step).slot(), slot);
                                assert_eq!(model.insert(id, step), None);
                            }
                        }
                    }
                }
                3 => {
                    if let Some(permit) = held.pop() {
                        let spare = linked::Spare::under(&mut table, permit);
                        assert_eq!(spare.slot().get() as usize, model.len() + 1);
                    }
                }
                4 => match table.entry(Id(id)) {
                    Ok(Entry::Occupied(found)) => {
                        assert_eq!(model.get(&id), Some(&found.get().body));
                    }
                    Ok(Entry::Vacant(place)) => {
                        place.insert(step);
                        assert_eq!(model.insert(id, step), None);
                    }
                    Err(_) => assert_eq!(model.len() + held.len(), limit),
                },
                _ => {
                    let gone = table.occupied(Id(id)).map(|found| found.into_inner().body);
                    assert_eq!(gone, model.remove(&id));
                }
            }
            assert_eq!(table.pool().rows().len(), model.len());
            assert!(model.len() + held.len() <= limit);
            assert_eq!(table.spare().is_none(), model.len() + held.len() == limit);
            for (id, body) in &model {
                assert_eq!(table.get(Id(*id)).map(|peer| peer.body), Some(*body));
            }
        }
    });
}

#[test]
fn split_reaches_side() {
    let pool = Rows {
        rows: (0..3).map(|_| None).collect(),
        sides: vec![0; 3],
    };
    let mut table = linked::Table::with(pool, Cells::<[Option<linked::Link>; 8]>::new(), [])
        .expect("the plane exceeds the pool");
    for (at, id) in [(1u32, 10u64), (3, 30)] {
        let slot = NonZero::new(at).expect("one-based");
        let Ok(Entry::Vacant(spare)) = linked::Spare::at(&mut table, slot) else {
            panic!("vacant");
        };
        assert_eq!(spare.push(Id(id).make(id)), slot);
    }
    let mut held = table.held(NonZero::new(3).expect("one-based")).expect("listed");
    let (peer, side) = held.split();
    peer.body += 1;
    *side += 5;
    let mut found = table.occupied(Id(30)).expect("listed");
    let (peer, side) = found.split();
    assert_eq!((peer.body, *side), (31, 5));
    *side += peer.id as u32;
    let mut other = table.occupied(Id(10)).expect("listed");
    let (peer, side) = other.split();
    assert_eq!((peer.body, *side), (10, 0));
    assert_eq!(table.pool().sides, [0, 0, 35]);
}

#[test]
fn named_rows_sit_as_told() {
    let pool = Rows {
        rows: (0..7).map(|_| None).collect(),
        sides: Vec::new(),
    };
    let mut table = linked::Table::with(pool, Cells::<[Option<linked::Link>; 16]>::new(), [])
        .expect("the plane exceeds the pool");
    let mut rng = Rng(53);
    let mut model: HashMap<u64, (NonZero<u32>, u64)> = HashMap::new();
    for step in 0..80_000u64 {
        let id = rng.next() % 19;
        let slot = NonZero::new(rng.next() as u32 % 9 + 1).expect("one-based");
        let sitter = model.iter().find(|(_, row)| row.0 == slot).map(|(id, _)| *id);
        if rng.next().is_multiple_of(3) {
            let gone = table.held(slot).map(|held| held.into_inner().id);
            assert_eq!(gone, sitter);
            if let Some(id) = gone {
                model.remove(&id);
            }
        } else {
            match linked::Spare::at(&mut table, slot) {
                Err(Outside) => assert!(slot.get() > 7),
                Ok(Entry::Occupied(held)) => {
                    assert_eq!((Some(held.get().id), held.slot()), (sitter, slot));
                }
                Ok(Entry::Vacant(spare)) => {
                    assert_eq!((sitter, spare.slot()), (None, slot));
                    match spare.entry(Id(id)) {
                        Entry::Occupied(found) => {
                            let known = model.get(&id).expect("the model holds the same keys");
                            assert_eq!((found.slot(), found.get().body), *known);
                        }
                        Entry::Vacant(place) => {
                            assert_eq!(place.insert(step).slot(), slot);
                            assert_eq!(model.insert(id, (slot, step)), None);
                        }
                    }
                }
            }
        }
        for (id, (slot, body)) in &model {
            assert_eq!(table.get(Id(*id)).map(|peer| peer.body), Some(*body));
            let held = table.held(*slot).expect("a named row is listed");
            assert_eq!(held.get().id, *id);
        }
    }
}

#[test]
fn views_by_slot_and_handle() {
    type Parking = Slab<Peer, (), { u32::MAX }, false, u8>;
    let mut table =
        linked::Table::<Parking, Links>::try_new(plan(8)).expect("eight rows are allocated");
    let mut keys = Vec::new();
    for id in 1..=4u64 {
        let Ok(Entry::Vacant(place)) = table.entry(Id(id)) else {
            panic!("a fresh key over a pool with room is vacant");
        };
        let found = place.insert(id * 10);
        keys.push((found.slot(), found.key()));
    }
    let (first, second, third) = (keys[0], keys[1], keys[2]);
    let Some(Entry::Occupied(lodger)) = table.pool().lodged(first.0) else {
        panic!("the first slot is listed");
    };
    assert_eq!((lodger.get().id, lodger.get().body), (1, 10));
    assert_eq!((lodger.slot(), lodger.key()), first);
    assert!(table.pool().lodged(NonZero::new(9).expect("one-based")).is_none());
    for (slot, key) in &keys {
        assert_eq!(Parking::slot(*key), Some(*slot));
    }
    let forged = key::Handle::from_parts(key::Parts::new(u32::MAX, first.1.generation()));
    assert_eq!(Parking::slot(forged), None);

    let held = pool::Held::exact(&mut table, second.1).expect("the handle is current");
    assert_eq!((held.slot(), held.key(), held.get().id), (second.0, second.1, 2));
    let other = unsafe { depot::raw::Proof::<_, Initialized<()>>::new((&held, third.0)) };
    assert_eq!(pool::Held::project(other).id, 3);
    let loose = held.unlink(7);
    assert_eq!((loose.slot(), loose.key()), second);
    let Some(Entry::Vacant((lodger, 7))) = table.pool().lodged(second.0) else {
        panic!("the second slot is parked under its mark");
    };
    assert_eq!((lodger.get().id, lodger.get().body), (2, 20));
    assert_eq!((lodger.slot(), lodger.key()), second);
    let by_key = Parking::slot(second.1).and_then(|slot| table.pool().lodged(slot));
    assert!(matches!(by_key, Some(Entry::Vacant((view, 7))) if view.key() == second.1));
    assert!(pool::Held::exact(&mut table, second.1).is_none());
    assert!(table.get(Id(2)).is_none());

    let found = table.occupied(Id(1)).expect("the first key is listed");
    assert_eq!(found.key(), first.1);
    let other = unsafe { depot::raw::Proof::<_, Initialized<()>>::new((&found, third.0)) };
    assert_eq!(linked::Occupied::project(other).id, 3);

    let fourth = keys[3];
    let mut ours = pool::Held::exact(&mut table, first.1).expect("the handle is current");
    assert!(ours.evict(first.0).is_none());
    assert!(ours.evict(second.0).is_none());
    assert!(ours.evict(NonZero::new(9).expect("one-based")).is_none());
    assert_eq!(ours.evict(fourth.0).map(|peer| peer.id), Some(4));
    assert!(ours.evict(fourth.0).is_none());
    ours.get_mut().body = 11;
    assert_eq!((ours.slot(), ours.key(), ours.get().body), (first.0, first.1, 11));
    assert!(table.get(Id(4)).is_none());
    assert!(table.pool().lodged(fourth.0).is_none());
    assert_eq!(table.get(Id(1)).map(|peer| peer.body), Some(11));

    let gone = pool::Held::exact(&mut table, third.1).expect("the handle is current");
    assert_eq!(gone.into_inner().id, 3);
    assert!(table.pool().lodged(third.0).is_none());
    assert!(pool::Held::exact(&mut table, third.1).is_none());
    let Ok(Entry::Vacant(place)) = table.entry(Id(9)) else {
        panic!("a fresh key over a pool with room is vacant");
    };
    let next = place.insert(90);
    let fresh = (next.slot(), next.key());
    assert_eq!(fresh.0, third.0);
    assert_ne!(fresh.1, third.1);
    assert!(pool::Held::exact(&mut table, third.1).is_none());
    let again = pool::Held::exact(&mut table, fresh.1).expect("the handle is current");
    assert_eq!((again.slot(), again.get().id), (third.0, 9));

    let mut dense =
        linked::Table::<Dense<Peer>, Links>::try_new(plan(4)).expect("four rows are allocated");
    let slot = dense.spare().expect("an empty pool has room").push(Id(5).make(50));
    assert!(matches!(
        dense.pool().lodged(slot),
        Some(Entry::Occupied(view)) if (view.get().id, view.get().body) == (5, 50)
    ));
    assert!(dense.pool().lodged(NonZero::new(2).expect("one-based")).is_none());
}

#[test]
fn found_by_handle_either() {
    type Parking = Slab<Peer, (), { u32::MAX }, false, u8>;
    let mut table =
        linked::Table::<Parking, Links>::try_new(plan(4)).expect("four rows are allocated");
    let mut keys = Vec::new();
    for id in 1..=3u64 {
        let Ok(Entry::Vacant(place)) = table.entry(Id(id)) else {
            panic!("a fresh key over a pool with room is vacant");
        };
        let found = place.insert(id * 10);
        keys.push((found.slot(), found.key()));
    }
    let (first, second, third) = (keys[0], keys[1], keys[2]);
    let _ = pool::Held::exact(&mut table, second.1).expect("the handle is current").unlink(7);

    let Some(Entry::Occupied(view)) = pool::Lodger::found(table.pool(), first.1) else {
        panic!("the first handle names a listed row");
    };
    assert_eq!((view.slot(), view.key(), view.get().body), (first.0, first.1, 10));
    let Some(Entry::Vacant((view, 7))) = pool::Lodger::found(table.pool(), second.1) else {
        panic!("the second handle names a row parked under its mark");
    };
    assert_eq!((view.slot(), view.key(), view.get().body), (second.0, second.1, 20));
    let forged = key::Handle::from_parts(key::Parts::new(u32::MAX, first.1.generation()));
    assert!(pool::Lodger::found(table.pool(), forged).is_none());
    let beyond = key::Handle::from_parts(key::Parts::new(4, first.1.generation()));
    assert!(pool::Lodger::found(table.pool(), beyond).is_none());

    let Some(Entry::Occupied(mut held)) = pool::Loose::found(&mut table, first.1) else {
        panic!("the first handle names a listed row");
    };
    held.get_mut().body = 11;
    assert_eq!((held.slot(), held.key()), first);
    assert!(table.get(Id(2)).is_none());
    let Some(Entry::Vacant((mut loose, 7))) = pool::Loose::found(&mut table, second.1) else {
        panic!("the second handle names a row parked under its mark");
    };
    loose.set(8);
    assert_eq!((loose.slot(), loose.key(), loose.get().body), (second.0, second.1, 20));
    assert_eq!(loose.link().get().id, 2);
    assert_eq!(table.get(Id(2)).map(|peer| peer.body), Some(20));
    assert!(matches!(
        pool::Loose::found(&mut table, second.1),
        Some(Entry::Occupied(held)) if held.get().id == 2
    ));

    let _ = pool::Held::exact(&mut table, third.1).expect("the handle is current").unlink(9);
    let Some(Entry::Vacant((loose, 9))) = pool::Loose::found(&mut table, third.1) else {
        panic!("the third handle names a row parked under its mark");
    };
    assert_eq!(loose.into_inner().id, 3);
    assert!(pool::Loose::found(&mut table, third.1).is_none());
    assert!(pool::Lodger::found(table.pool(), third.1).is_none());
    let Ok(Entry::Vacant(place)) = table.entry(Id(9)) else {
        panic!("a fresh key over a pool with room is vacant");
    };
    let next = place.insert(90);
    let fresh = (next.slot(), next.key());
    assert_eq!(fresh.0, third.0);
    assert!(pool::Loose::found(&mut table, third.1).is_none());
    assert!(pool::Lodger::found(table.pool(), third.1).is_none());
    assert!(matches!(
        pool::Lodger::found(table.pool(), fresh.1),
        Some(Entry::Occupied(view)) if view.get().id == 9
    ));
    assert_eq!(table.get(Id(1)).map(|peer| peer.body), Some(11));

    let mut held = table.find(Id(9)).expect("the key is listed");
    assert_eq!((held.slot(), held.key(), held.get().id), (fresh.0, fresh.1, 9));
    held.get_mut().body = 91;
    assert_eq!(held.into_inner().body, 91);
    assert!(table.find(Id(9)).is_none());
    assert!(table.find(Id(3)).is_none());
}

struct Owner {
    id: u64,
    life: Rc<()>,
}

impl Cell for Owner {
    fn home(&self) -> u64 {
        self.id % 3
    }
}

impl Probe<Owner> for Id {
    fn hash(self) -> u64 {
        self.0 % 3
    }

    fn same(self, owner: &Owner) -> Option<&Owner> {
        (owner.id == self.0).then_some(owner)
    }
}

impl Key<Owner> for Id {
    type Rest = Rc<()>;

    fn make(self, rest: Rc<()>) -> Owner {
        Owner {
            id: self.0,
            life: rest,
        }
    }
}

#[derive(Clone, Copy)]
struct Whole<'v>(&'v Owner);

impl Probe<Owner> for Whole<'_> {
    fn hash(self) -> u64 {
        self.0.home()
    }

    fn same(self, owner: &Owner) -> Option<&Owner> {
        (owner.id == self.0.id).then_some(owner)
    }
}

const _: () = {
    type Place<'a, Q> = linked::Vacant<'a, Dense<Owner>, Links, Q>;
    assert!(size_of::<Place<'static, ()>>() == size_of::<Place<'static, Id>>() - size_of::<Id>());
    assert!(size_of::<Place<'static, ()>>() == 7 * size_of::<usize>());
    assert!(
        size_of::<Place<'static, ()>>() == size_of::<linked::Stay<'static, Dense<Owner>, Links>>()
    );
};

#[test]
fn fixed_cells_plan_pool() {
    type Fronts = Fixed<Option<linked::Link>, 8>;
    let life = Rc::new(());
    let mut dense = linked::Table::<Dense<Owner>, Fronts>::try_new(()).expect("eight cells");
    let mut slab = linked::Table::<Slab<Owner>, Fronts>::try_new(()).expect("eight cells");
    assert_eq!((dense.pool().limit(), slab.pool().limit()), (4, 4));
    for id in 0..4u64 {
        let Ok(Entry::Vacant(place)) = dense.entry(Id(id)) else {
            panic!("a fresh key over a pool with room is vacant");
        };
        place.insert(Rc::clone(&life));
        let Ok(Entry::Vacant(place)) = slab.entry(Id(id)) else {
            panic!("a fresh key over a pool with room is vacant");
        };
        place.insert(Rc::clone(&life));
    }
    assert!(matches!(dense.entry(Id(9)), Err(Full)));
    assert!(matches!(slab.entry(Id(9)), Err(Full)));
    for id in 0..4u64 {
        assert_eq!(dense.get(Id(id)).map(|owner| owner.id), Some(id));
        assert_eq!(slab.get(Id(id)).map(|owner| owner.id), Some(id));
    }
    assert_eq!(Rc::strong_count(&life), 9);
    drop((dense, slab));
    assert_eq!(Rc::strong_count(&life), 1);
}

#[test]
fn bare_room_takes_whole() {
    let life = Rc::new(());
    let mut table =
        linked::Table::<Dense<Owner>, Links>::try_new(plan(6)).expect("six rows are allocated");
    for round in 0..2 {
        for id in 0..6u64 {
            let value = Owner {
                id,
                life: Rc::clone(&life),
            };
            match table.entry(Whole(&value)).expect("the pool has room or the key") {
                Entry::Occupied(mut row) => {
                    assert_eq!(round, 1);
                    *row.get_mut() = value;
                }
                Entry::Vacant(place) => {
                    assert_eq!(round, 0);
                    let row = place.bare().push(value);
                    assert_eq!((row.get().id, u64::from(row.slot().get())), (id, id + 1));
                }
            }
        }
        assert_eq!((Rc::strong_count(&life), table.pool().rows().len()), (7, 6));
    }
    for id in 0..6u64 {
        assert_eq!(table.get(Id(id)).map(|owner| owner.id), Some(id));
    }
    let gone = table.occupied(Id(4)).expect("the key is listed").into_inner();
    assert_eq!(gone.id, 4);
    drop(gone);
    let Ok(Entry::Vacant(place)) = table.entry(Id(4)) else {
        panic!("the removed key is vacant");
    };
    assert_eq!(place.push(Owner { id: 4, life: Rc::clone(&life) }).get().id, 4);
    assert_eq!(table.get(Id(4)).map(|owner| owner.id), Some(4));
    drop(table);
    assert_eq!(Rc::strong_count(&life), 1);
}

#[test]
fn dense_rows_drop_once() {
    let life = Rc::new(());
    let mut table =
        linked::Table::<Dense<Owner>, Links>::try_new(plan(6)).expect("six rows are allocated");
    assert_eq!(table.pool().limit(), 6);
    for id in 0..6u64 {
        let Ok(Entry::Vacant(place)) = table.entry(Id(id)) else {
            panic!("a fresh key over a pool with room is vacant");
        };
        assert_eq!(u64::from(place.insert(Rc::clone(&life)).slot().get()), id + 1);
    }
    assert_eq!(Rc::strong_count(&life), 7);
    assert!(matches!(table.entry(Id(9)), Err(Full)));
    assert!(table.spare().is_none());

    let gone = table.occupied(Id(2)).expect("the key is listed").into_inner();
    assert_eq!((gone.id, Rc::strong_count(&gone.life)), (2, 7));
    drop(gone);
    assert_eq!((Rc::strong_count(&life), table.pool().rows().len()), (6, 5));
    for id in [0, 1, 3, 4, 5] {
        assert_eq!(table.get(Id(id)).map(|owner| owner.id), Some(id));
    }
    assert!(table.get(Id(2)).is_none());

    table.clear();
    assert_eq!((Rc::strong_count(&life), table.pool().rows().len()), (1, 0));
    for id in 10..13u64 {
        let Ok(Entry::Vacant(place)) = table.entry(Id(id)) else {
            panic!("a cleared pool has room");
        };
        place.insert(Rc::clone(&life));
    }
    assert_eq!(Rc::strong_count(&life), 4);
    drop(table);
    assert_eq!(Rc::strong_count(&life), 1);
}
