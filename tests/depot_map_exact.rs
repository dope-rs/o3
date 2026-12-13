pub mod common;

use std::{cell::Cell, iter, num::NonZero, rc::Rc};

use common::depot::model::Lcg;
use o3::depot::{
    map::{Entry, Plan, keyed::exact},
    raw::Proof,
};

const WORD: usize = size_of::<usize>();
const SHIFT: NonZero<u64> = NonZero::<u64>::MIN.saturating_add(u32::MAX as u64);

type Chain = exact::Table<Pair, Node, Cell<Option<u32>>>;

type Slot<K, P> = exact::Slot<'static, K, u64, (), P>;

const _: () = assert!(size_of::<exact::Table<Pair, u64>>() == 2 * WORD);
const _: () = assert!(size_of::<Chain>() == 3 * WORD);

const _: () = assert!(size_of::<Slot<Pair, exact::phase::Occupied>>() == 3 * WORD);
const _: () = assert!(size_of::<Slot<Pair, exact::phase::Vacant>>() == 3 * WORD);
const _: () = assert!(size_of::<exact::Peer<'static, Pair, u64>>() == 2 * WORD);
const _: () = assert!(size_of::<exact::Stored<Pair>>() == 2 * WORD);
const _: () = assert!(size_of::<Option<exact::Stored<Pair>>>() == 2 * WORD);
const _: () = assert!(size_of::<exact::Row<Pair, u64>>() == 2 * size_of::<u64>());
const _: () = assert!(size_of::<Wide>() == 2 * size_of::<u64>());
const _: () = assert!(size_of::<exact::Row<Wide, u64>>() == 2 * size_of::<u64>());
const _: () = assert!(size_of::<Slot<Wide, exact::phase::Occupied>>() == 4 * WORD);
const _: () = assert!(size_of::<Slot<Wide, exact::phase::Vacant>>() == 4 * WORD);
const _: () = assert!(std::mem::offset_of!(Probe, value) == 8);

#[repr(C)]
struct Probe {
    word: u64,
    value: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Task(NonZero<u64>);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Pair {
    id: NonZero<u32>,
    slot: u32,
}

impl exact::Index for Task {
    fn index(self) -> usize {
        self.0.get() as u32 as usize
    }

    fn word(self) -> NonZero<u64> {
        self.0
    }

    fn key(word: exact::Stored<Self>) -> Self {
        Self(word.get())
    }
}

impl exact::Index for Pair {
    fn index(self) -> usize {
        self.slot as usize
    }

    fn word(self) -> NonZero<u64> {
        NonZero::<u64>::from(self.id).saturating_mul(SHIFT) | u64::from(self.slot)
    }

    fn key(word: exact::Stored<Self>) -> Self {
        let raw = word.get().get();
        Self {
            id: NonZero::new((raw >> 32) as u32).expect("a stored word keeps its id"),
            slot: raw as u32,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Wide {
    epoch: NonZero<u64>,
    slot: NonZero<u32>,
}

impl exact::Index for Wide {
    fn index(self) -> usize {
        (self.slot.get() - 1) as usize
    }

    fn word(self) -> NonZero<u64> {
        self.epoch
    }

    fn key(word: exact::Stored<Self>) -> Self {
        Self {
            epoch: word.get(),
            slot: NonZero::new(word.index() as u32 + 1).expect("an index plus one is not zero"),
        }
    }
}

fn wide(epoch: u64, slot: u32) -> Wide {
    Wide {
        epoch: NonZero::new(epoch).expect("test epochs start at one"),
        slot: NonZero::new(slot).expect("test slots start at one"),
    }
}

#[test]
fn place_completes_word() {
    let mut table = exact::Table::<Wide, u64>::try_new(plan(8)).expect("table");
    let limit = table.limit();
    for slot in 1..=limit as u32 {
        let key = wide(u64::MAX - u64::from(slot), slot);
        match table.entry(key) {
            Ok(Entry::Vacant(place)) => {
                assert_eq!(place.key(), key);
                assert_eq!(place.insert(u64::from(slot)).key(), key);
            }
            _ => panic!("slot {slot} starts vacant"),
        }
    }
    assert_eq!(table.len(), limit);
    for slot in 1..=limit as u32 {
        let key = wide(u64::MAX - u64::from(slot), slot);
        let index = (slot - 1) as usize;
        assert_eq!(table.get(key), Some(&u64::from(slot)));
        assert_eq!(table.get(wide(u64::from(slot), slot)), None);
        assert_eq!(table.scan(iter::once(index)).expect("occupied").key(), key);
        let peer = exact::Row::peer(unsafe { Proof::initialized((table.rows(), index)) });
        assert_eq!(peer.key(), key);
        let seat = exact::Table::adopt(unsafe { Proof::initialized((&mut table, index)) });
        assert_eq!(seat.key(), key);
        let other = wide(7, slot);
        match table.entry(other) {
            Err(exact::Refusal::Held { key: asked, stored }) => {
                assert_eq!(asked, other);
                assert_eq!(stored, key);
            }
            _ => panic!("another epoch of slot {slot} is refused"),
        }
    }
    let outside = wide(1, limit as u32 + 1);
    assert_eq!(
        table.entry(outside).err(),
        Some(exact::Refusal::Outside {
            key: outside,
            index: limit,
            limit
        })
    );
    for slot in 1..=limit as u32 {
        let key = wide(u64::MAX - u64::from(slot), slot);
        match table.entry(key) {
            Ok(Entry::Occupied(row)) => assert_eq!(row.into_inner(), u64::from(slot)),
            _ => panic!("slot {slot} is held"),
        }
        assert_eq!(table.get(key), None);
        let next = wide(u64::from(slot), slot);
        match table.entry(next) {
            Ok(Entry::Vacant(place)) => drop(place.insert(0)),
            _ => panic!("slot {slot} is vacant again"),
        }
        let index = (slot - 1) as usize;
        assert_eq!(table.scan(iter::once(index)).expect("occupied").key(), next);
    }
}

struct Node {
    next: Cell<Option<u32>>,
    name: String,
    drops: Rc<Cell<u32>>,
}

impl Drop for Node {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}

fn plan(capacity: usize) -> Plan {
    Plan::new(capacity).expect("a small plan is valid")
}

fn pair(id: u32, slot: u32) -> Pair {
    Pair {
        id: NonZero::new(id).expect("test ids are nonzero"),
        slot,
    }
}

fn task(id: u32, slot: u32) -> Task {
    Task(NonZero::new((u64::from(id) << 32) | u64::from(slot)).expect("test ids are nonzero"))
}

fn node(name: &str, drops: &Rc<Cell<u32>>) -> Node {
    Node {
        next: Cell::new(None),
        name: name.to_string(),
        drops: Rc::clone(drops),
    }
}

#[test]
fn key_shapes_agree() {
    let mut packed: exact::Table<Pair, u32> = exact::Table::try_new(plan(8)).expect("allocates");
    let mut niche: exact::Table<Task, u32> = exact::Table::try_new(plan(8)).expect("allocates");
    let mut rng = Lcg::<1_442_695_040_888_963_407>::new(7);
    let mut model = [None::<(u32, u32)>; 8];
    for step in 0..20_000u32 {
        let state = rng.advance();
        let slot = (state >> 33) as u32 % 9;
        let id = 1 + (state >> 40) as u32 % 3;
        let held = model.get(slot as usize).copied().flatten();
        match (packed.entry(pair(id, slot)), niche.entry(task(id, slot))) {
            (Ok(Entry::Vacant(first)), Ok(Entry::Vacant(other))) => {
                assert_eq!(held, None);
                assert_eq!((first.key(), other.key()), (pair(id, slot), task(id, slot)));
                first.insert(step);
                other.insert(step);
                model[slot as usize] = Some((id, step));
            }
            (Ok(Entry::Occupied(first)), Ok(Entry::Occupied(other))) => {
                assert_eq!(held, Some((id, *first.get())));
                assert_eq!(first.get(), other.get());
                if state & 1 == 0 {
                    assert_eq!(first.into_inner(), other.into_inner());
                    model[slot as usize] = None;
                }
            }
            (Err(first), Err(other)) => match held {
                Some((stored, _)) => {
                    assert_eq!(
                        first,
                        exact::Refusal::Held {
                            key: pair(id, slot),
                            stored: pair(stored, slot)
                        }
                    );
                    assert_eq!(
                        other,
                        exact::Refusal::Held {
                            key: task(id, slot),
                            stored: task(stored, slot)
                        }
                    );
                }
                None => {
                    assert_eq!(slot, 8);
                    assert_eq!(
                        first,
                        exact::Refusal::Outside {
                            key: pair(id, slot),
                            index: 8,
                            limit: 8
                        }
                    );
                    assert!(matches!(other, exact::Refusal::Outside { index: 8, .. }));
                }
            },
            _ => panic!("both key shapes select the same state"),
        }
        let live = model.iter().flatten().count();
        assert_eq!((packed.len(), niche.len()), (live, live));
        for (at, held) in model.iter().enumerate() {
            let seen = packed
                .scan(iter::once(at))
                .map(|row| (row.key().id.get(), *row.get()));
            assert_eq!(seen, *held);
            let seen = niche
                .scan(iter::once(at))
                .map(|row| ((row.key().0.get() >> 32) as u32, *row.get()));
            assert_eq!(seen, *held);
            if let Some((id, value)) = held {
                assert_eq!(packed.get(pair(*id, at as u32)), Some(value));
                assert_eq!(niche.get(task(*id, at as u32)), Some(value));
                assert_eq!(packed.get(pair(*id + 1, at as u32)), None);
            } else {
                assert_eq!(packed.get(pair(1, at as u32)), None);
                assert_eq!(niche.get(task(1, at as u32)), None);
            }
        }
    }
}

#[test]
fn view_reaches_peers() {
    let drops = Rc::new(Cell::new(0));
    let mut table: Chain = exact::Table::try_new(plan(4)).expect("allocates");
    assert_eq!(table.head().get(), None);
    for slot in 0..3u32 {
        match table.entry(pair(9, slot)) {
            Ok(Entry::Vacant(blank)) => {
                let last = blank.root().head().replace(Some(slot));
                let taken = blank.insert(node(&format!("n{slot}"), &drops));
                taken.get().next.set(last);
            }
            _ => panic!("the row starts vacant"),
        }
    }
    let Ok(Entry::Occupied(mut held)) = table.entry(pair(9, 2)) else {
        panic!("the row is occupied");
    };
    let next = held
        .get()
        .next
        .get()
        .expect("the newest row links the one before");
    let peer = exact::Row::peer(unsafe { Proof::initialized((held.root().rows(), next as usize)) });
    assert_eq!(peer.key(), pair(9, 1));
    let hook = unsafe { &(*peer.as_ptr()).next };
    assert_eq!(hook.replace(None), Some(0));
    held.get_mut().name.push('!');
    assert_eq!(unsafe { &(*held.as_ptr()).name }, "n2!");
    assert_eq!(held.root().len(), 3);
    held.root().head().set(Some(1));
    let blank = held.into_uninit();
    assert_eq!(blank.root().len(), 2);
    assert_eq!(blank.key(), pair(9, 2));
    assert_eq!(drops.get(), 0);
    let mut blank = blank;
    unsafe { blank.get_mut().assume_init_drop() };
    assert_eq!(drops.get(), 1);
    blank.get_mut().write(node("again", &drops));
    let taken = exact::Slot::assume_init(unsafe { Proof::initialized(blank) });
    assert_eq!(taken.detach().name, "again");
    assert_eq!(table.len(), 3);
    let front = table.head().get().expect("the head names a row");
    let adopted = exact::Table::adopt(unsafe { Proof::initialized((&mut table, front as usize)) });
    assert_eq!(adopted.key(), pair(9, 1));
    assert_eq!(adopted.get().next.get(), None);
    assert_eq!(adopted.into_inner().name, "n1");
    assert_eq!(drops.get(), 2);
    *table.head_mut() = Cell::new(None);
    let mut names: Vec<&str> = table.values().map(|node| node.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["again", "n0"]);
    assert_eq!(table.limit(), 4);
    table.clear();
    assert!(table.is_empty());
    assert_eq!(drops.get(), 4);
    assert!(table.get(pair(9, 0)).is_none());
    match table.entry(pair(3, 0)) {
        Ok(Entry::Vacant(blank)) => drop(blank.insert(node("last", &drops))),
        _ => panic!("a cleared row is vacant"),
    }
    drop(table);
    assert_eq!(drops.get(), 5);
}
