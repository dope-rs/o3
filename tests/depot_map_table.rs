pub mod common;

use std::{collections::HashMap, iter, num::NonZero, rc::Rc};

use common::depot::{
    map::{Id, Record, Slots},
    model::Lcg,
};
use o3::depot::map::{
    Entry, Plan,
    keyed::{
        Cell, Cells, Dense, Fixed, Homes, Key, Probe, Store, exact, inline, linked,
        pool::{Live, Owner as _, Room, Sight},
        raw::Adopt,
        ring::Ring,
    },
};
use o3::{base::cell::region, depot};

const WORD: usize = size_of::<usize>();

const _: () = assert!(size_of::<inline::Occupied<'static, Item>>() == 4 * WORD);
const _: () = assert!(size_of::<inline::Vacant<'static, Item, Id>>() == 5 * WORD);
const _: () = assert!(size_of::<inline::Occupied<'static, Item, ()>>() == 3 * WORD);
const _: () = assert!(size_of::<inline::Vacant<'static, Item, Id, ()>>() == 4 * WORD);
const _: () = assert!(size_of::<Cells<&[Option<Item>]>>() == size_of::<&[Option<Item>]>());
const _: () =
    assert!(size_of::<exact::Slot<'static, Lane, u64, (), exact::phase::Occupied>>() == 3 * WORD);
const _: () =
    assert!(size_of::<exact::Slot<'static, Lane, u64, (), exact::phase::Vacant>>() == 3 * WORD);
const _: () = assert!(size_of::<Live<Dense<Node>>>() == size_of::<u32>());
const _: () = assert!(size_of::<Room<'_, Dense<Node>>>() == 2 * WORD);
const _: () = assert!(size_of::<Option<Room<'_, Dense<Node>>>>() == 2 * WORD);
const _: () = assert!(size_of::<linked::Link>() == 3 * size_of::<u32>());
const _: () = assert!(size_of::<Option<linked::Link>>() == 3 * size_of::<u32>());
const _: () = assert!(size_of::<Cells<[Option<Item>; 8]>>() == 8 * size_of::<Option<Item>>());

type Item = Record<u64, 5>;

#[derive(Clone, Copy)]
struct Name(u64);

#[derive(Clone, Copy)]
struct Tag(u64);

struct Node {
    name: u64,
    tag: u64,
}

impl Cell for Node {
    fn home(&self) -> u64 {
        self.name % 3
    }
}

impl Homes<1> for Node {
    fn homes(&self) -> [u64; 1] {
        [self.tag % 3]
    }
}

impl Probe<Node> for Name {
    fn hash(self) -> u64 {
        self.0 % 3
    }

    fn same(self, item: &Node) -> Option<&Node> {
        (item.name == self.0).then_some(item)
    }
}

impl Probe<Node, 1> for Tag {
    fn hash(self) -> u64 {
        self.0 % 3
    }

    fn same(self, item: &Node) -> Option<&Node> {
        (item.tag == self.0).then_some(item)
    }
}

impl Key<Node> for Name {
    type Rest = u64;

    fn make(self, rest: u64) -> Node {
        Node {
            name: self.0,
            tag: rest,
        }
    }
}

type Guest = Record<(), 3>;

fn sit<'id>(
    table: &mut linked::Table<Slots<Guest>, [Option<linked::Link>; 16], region::Identity<'id>>,
    ip: u64,
) -> Option<linked::Seat<region::Identity<'id>>> {
    match table.entry(Id(ip)) {
        Ok(Entry::Occupied(mut found)) => found.seat(NonZero::<u32>::MIN.saturating_add(1)),
        Ok(Entry::Vacant(place)) => Some(place.seat(())),
        Err(_) => None,
    }
}

#[test]
fn seats_keep_the_record() {
    region::Seed::scope(&mut (), |seed, _| {
        let mut table = linked::Table::with(Slots::new(2), Cells::new(), [])
            .expect("planes exceed the pool")
            .brand(seed.token());
        let first = sit(&mut table, 7).expect("room for one guest");
        let again = sit(&mut table, 7).expect("the same guest sits twice");
        let other = sit(&mut table, 10).expect("room for a second guest");
        assert_eq!(table.seats(&other), 1);
        assert!(sit(&mut table, 13).is_none());
        assert_eq!(table.seats(&first), 2);
        assert!(sit(&mut table, 7).is_none());
        assert_eq!(table.seats(&first), 2);
        assert!(table.leave(first).is_none());
        assert_eq!(table.seats(&again), 1);
        assert_eq!(table.leave(other).map(|guest| guest.id), Some(10));
        assert!(table.get(Id(10)).is_none());
        assert_eq!(table.seated(&again).id, 7);
        assert_eq!(table.leave(again).map(|guest| guest.id), Some(7));
        assert!(table.get(Id(7)).is_none());
        assert!(sit(&mut table, 13).is_some());
    });
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Lane(NonZero<u16>);

impl exact::Index for Lane {
    fn index(self) -> usize {
        usize::from(self.0.get() & 7)
    }

    fn word(self) -> NonZero<u64> {
        self.0.into()
    }

    fn key(word: exact::Stored<Self>) -> Self {
        Self(NonZero::try_from(word.get()).expect("a stored word is a lane"))
    }
}

fn lane(raw: u16) -> Lane {
    Lane(NonZero::new(raw).expect("a lane number is not zero"))
}

fn drive<S: Store<Option<Item>>>(table: &mut inline::Table<Item, S>, seed: u64) {
    let mut rng = Lcg::new(seed);
    let mut model = HashMap::new();
    for step in 0..40_000u64 {
        let id = rng.upper() % 23;
        match rng.upper() % 5 {
            0 | 1 => match table.entry(Id(id)) {
                Ok(Entry::Occupied(mut found)) => {
                    assert_eq!(model.insert(id, step), Some(found.get().body));
                    found.get_mut().body = step;
                }
                Ok(Entry::Vacant(place)) => {
                    assert_eq!(place.key().0, id);
                    assert_eq!(place.insert(step).get().id, id);
                    assert_eq!(model.insert(id, step), None);
                }
                Err(_) => {
                    assert_eq!(model.len(), table.limit());
                    assert!(!model.contains_key(&id));
                }
            },
            2 => assert_eq!(
                table.remove(Id(id)).map(|item| item.body),
                model.remove(&id)
            ),
            3 => {
                let gone = table.occupied(Id(id)).map(|found| found.into_inner().body);
                assert_eq!(gone, model.remove(&id));
            }
            _ => {
                if let Some(item) = table.get_mut(Id(id)) {
                    item.body += 1;
                    *model.get_mut(&id).expect("the model holds the same keys") += 1;
                }
            }
        }
        assert_eq!(table.len(), model.len());
        assert_eq!(table.is_empty(), model.is_empty());
        assert_eq!(
            table.get(Id(id)).map(|item| item.body),
            model.get(&id).copied()
        );
    }
    assert_eq!(table.values().count(), model.len());
    table.clear();
    assert!(table.is_empty());
    assert!(table.get(Id(1)).is_none());
}

#[test]
fn inline_matches_model() {
    let mut boxed = inline::Table::<Item, Box<[Option<Item>]>>::try_new(Plan::fixed::<9>())
        .expect("a small table allocates");
    drive(&mut boxed, 3);
    let mut fixed = inline::Table::<Item, [Option<Item>; 16]>::new();
    drive(&mut fixed, 4);
    let mut rows = [const { None }; 32];
    let mut lent = inline::Table::over(&mut rows[..]).expect("an empty power of two");
    drive(&mut lent, 5);
}

#[test]
fn inline_zero_capacity() {
    let mut table = inline::Table::<Item, Box<[Option<Item>]>>::try_new(Plan::fixed::<0>())
        .expect("one bucket allocates");
    assert!(table.get(Id(7)).is_none());
    assert!(table.entry(Id(7)).is_err());
    assert!(table.remove(Id(7)).is_none());
}

const _: () = assert!(
    size_of::<inline::Table<Item, [Option<Item>; 8]>>()
        == size_of::<Cells<[Option<Item>; 8]>>() + WORD
);

#[test]
fn limit_by_kind() {
    let boxed = inline::Table::<Item, Box<[Option<Item>]>>::try_new(Plan::fixed::<9>())
        .expect("a small table allocates");
    assert_eq!(boxed.limit(), 9);
    let mut fixed = inline::Table::<Item, [Option<Item>; 16]>::new();
    assert_eq!(fixed.limit(), 8);
    for id in 0..8 {
        match fixed.entry(Id(id)) {
            Ok(Entry::Vacant(place)) => assert_eq!(place.insert(id).get().id, id),
            _ => panic!("eight keys fit sixteen cells"),
        }
    }
    assert!(fixed.entry(Id(8)).is_err());
    assert!(matches!(fixed.entry(Id(3)), Ok(Entry::Occupied(_))));
    let mut rows = [const { None::<Item> }; 32];
    let lent = inline::Table::over(&mut rows[..]).expect("an empty power of two");
    assert_eq!(lent.limit(), 16);
}

#[test]
fn lent_rows_are_checked() {
    let mut odd = [const { None::<Item> }; 12];
    assert!(inline::Table::over(&mut odd[..]).is_err());
    let mut used = [const { None::<Item> }; 8];
    used[3] = Some(Id(3).make(0));
    assert!(inline::Table::over(&mut used[..]).is_err());
    let mut none: [Option<Item>; 0] = [];
    assert!(inline::Table::over(&mut none[..]).is_err());
}

type Kept = Record<Rc<()>, 4>;

#[test]
fn clear_drops_in_place() {
    let mark = Rc::new(());
    let mut table = inline::Table::<Kept, [Option<Kept>; 16]>::new();
    for id in 0..8u64 {
        match table.entry(Id(id)) {
            Ok(Entry::Vacant(place)) => drop(place.insert(Rc::clone(&mark))),
            _ => panic!("eight keys fit sixteen cells"),
        }
    }
    assert_eq!(Rc::strong_count(&mark), 9);
    for id in [0u64, 4, 1] {
        table
            .occupied(Id(id))
            .expect("the key was inserted")
            .clear();
        assert!(table.get(Id(id)).is_none());
    }
    assert_eq!((table.len(), Rc::strong_count(&mark)), (5, 6));
    for id in [2u64, 3, 5, 6, 7] {
        assert_eq!(table.get(Id(id)).map(|kept| kept.id), Some(id));
    }
    let mut rows = [const { None::<Kept> }; 8];
    let mut plane = unsafe { rows.as_mut_slice().adopt() };
    for id in [1u64, 5, 9] {
        match plane.entry(Id(id)) {
            Entry::Vacant(place) => drop(place.insert(Rc::clone(&mark))),
            Entry::Occupied(_) => panic!("the keys are distinct"),
        }
    }
    plane.occupied(Id(1)).expect("the key was inserted").clear();
    assert_eq!(Rc::strong_count(&mark), 8);
    assert_eq!(plane.get(Id(9)).map(|kept| kept.id), Some(9));
    assert_eq!(plane.get(Id(5)).map(|kept| kept.id), Some(5));
    let mut ring = Ring::new(Cells::<[Option<Kept>; 4]>::new(), table);
    for id in [16u64, 20] {
        match ring.entry(Id(id)) {
            Ok(Entry::Vacant(place)) => drop(place.insert(Rc::clone(&mark))),
            _ => panic!("the ring has room"),
        }
    }
    assert_eq!((ring.len(), Rc::strong_count(&mark)), (7, 10));
    for id in [16u64, 20, 2] {
        ring.occupied(Id(id)).expect("the key was inserted").clear();
        assert!(ring.get(Id(id)).is_none());
    }
    assert_eq!((ring.len(), Rc::strong_count(&mark)), (4, 7));
    assert!(
        ring.get(Id(6))
            .is_some_and(|kept| Rc::ptr_eq(&kept.body, &mark))
    );
}

fn newest(rows: &[Option<Item>], id: u64) -> Option<u64> {
    let plane: Cells<&[Option<Item>]> = unsafe { rows.adopt() };
    plane.get(Id(id)).map(|item| item.body)
}

#[test]
fn plane_matches_model() {
    let mut rng = Lcg::new(17);
    let mut rows = [const { None::<Item> }; 16];
    let mut model = HashMap::new();
    for step in 0..40_000u64 {
        let id = rng.upper() % 23;
        let mut plane = unsafe { rows.as_mut_slice().adopt() };
        match rng.upper() % 4 {
            0 | 1 => match plane.entry(Id(id)) {
                Entry::Occupied(mut found) => {
                    assert_eq!(model.insert(id, step), Some(found.get().body));
                    found.get_mut().body = step;
                }
                Entry::Vacant(place) if model.len() < 15 => {
                    assert_eq!(place.key().0, id);
                    assert_eq!(place.insert(step).get().body, step);
                    assert_eq!(model.insert(id, step), None);
                }
                Entry::Vacant(_) => assert_eq!(model.len(), 15),
            },
            _ => {
                let gone = plane.remove(Id(id)).map(|item| item.body);
                assert_eq!(gone, model.remove(&id));
            }
        }
        assert_eq!(rows.iter().flatten().count(), model.len());
        for (id, body) in &model {
            assert_eq!(newest(&rows, *id), Some(*body));
        }
    }
    let mut plane = unsafe { rows.as_mut_slice().adopt() };
    plane.clear();
    assert!(newest(&rows, 3).is_none());
    assert!(rows.iter().all(Option::is_none));

    let plane = unsafe { rows.as_mut_slice().adopt() };
    let Entry::Vacant(gap) = plane.into_entry(Id(3)) else {
        panic!("empty plane")
    };
    assert_eq!(gap.key().0, 3);
    gap.insert(7).body = 8;
    let plane = unsafe { rows.as_mut_slice().adopt() };
    let Entry::Occupied(held) = plane.into_entry(Id(3)) else {
        panic!("inserted key")
    };
    assert_eq!(held.get().body, 8);
}

#[test]
fn dense_matches_model() {
    let mut rng = Lcg::new(11);
    let mut table =
        linked::Table::<Dense<Node>, Box<[Option<linked::Link>]>>::try_new(Plan::fixed::<12>())
            .expect("a small table allocates");
    let mut model = HashMap::new();
    for step in 0..60_000u64 {
        let name = rng.upper() % 31;
        match rng.upper() % 4 {
            0 | 1 => match table.entry(Name(name)) {
                Ok(Entry::Occupied(mut found)) => {
                    assert_eq!(model.insert(name, step), Some(found.get().tag));
                    found.get_mut().tag = step;
                }
                Ok(Entry::Vacant(place)) => {
                    let slot = place.slot();
                    assert_eq!(place.insert(step).slot(), slot);
                    assert_eq!(model.insert(name, step), None);
                }
                Err(_) => assert_eq!(model.len(), 12),
            },
            2 => {
                let gone = table
                    .occupied(Name(name))
                    .map(|found| found.into_inner().tag);
                assert_eq!(gone, model.remove(&name));
            }
            _ => {
                let node = Node { name, tag: step };
                if model.contains_key(&name) {
                    continue;
                }
                match table.spare() {
                    Some(spare) => {
                        let named = spare.slot();
                        let slot = spare.push(node);
                        assert_eq!(slot, named);
                        let held = table.held(slot).expect("a pushed record is listed");
                        assert_eq!((held.slot(), held.get().name), (slot, name));
                        model.insert(name, step);
                    }
                    None => assert_eq!(model.len(), 12),
                }
            }
        }
        assert_eq!(table.pool().rows().len(), model.len());
        for (name, tag) in &model {
            assert_eq!(table.get(Name(*name)).map(|node| node.tag), Some(*tag));
        }
    }
}

#[test]
fn two_boxed_planes() {
    let mut table = linked::Table::<Dense<Node>, Box<[Option<linked::Link>]>, (), 1>::try_new(
        Plan::fixed::<4>(),
    )
    .expect("a small table allocates");
    for name in 0..4u64 {
        let node = Node {
            name,
            tag: 40 + name,
        };
        table.spare().expect("four rows fit").push(node);
    }
    assert!(table.spare().is_none());
    assert_eq!(table.get(Tag(42)).map(|node| node.name), Some(2));
    let name = table.get(Tag(41)).map(|node| node.name);
    assert_eq!(name, Some(1));
    let gone = table.occupied(Name(1)).map(|found| found.into_inner().tag);
    assert_eq!(gone, Some(41));
    assert!(table.get(Tag(41)).is_none());
    assert!(table.get(Name(1)).is_none());
    assert_eq!(table.get(Name(3)).map(|node| node.tag), Some(43));
    table.clear();
    assert!(table.pool().rows().is_empty());
    assert!(table.get(Name(3)).is_none());
    assert!(table.get(Tag(42)).is_none());
    for name in 0..4u64 {
        let node = Node {
            name,
            tag: 60 + name,
        };
        table.spare().expect("a cleared table has room").push(node);
    }
    assert_eq!(table.get(Tag(62)).map(|node| node.name), Some(2));
    assert_eq!(table.get(Name(0)).map(|node| node.tag), Some(60));
}

#[test]
fn two_indexes_stay_in_step() {
    let mut rng = Lcg::new(29);
    let first = Cells::<[Option<linked::Link>; 16]>::new();
    let other = Cells::<[Option<linked::Link>; 16]>::new();
    let mut table =
        linked::Table::with(Slots::<Node>::new(6), first, [other]).expect("planes exceed the pool");
    let mut model: HashMap<u64, (u64, NonZero<u32>)> = HashMap::new();
    let mut parked: Vec<(NonZero<u32>, u64, u64)> = Vec::new();
    for step in 0..60_000u64 {
        let name = rng.upper() % 17;
        let tag = 100 + step;
        match rng.upper() % 6 {
            0 | 1 => match table.entry(Name(name)) {
                Ok(Entry::Occupied(found)) => {
                    let known = model.get(&name).expect("the model holds the same keys");
                    assert_eq!((found.get().tag, found.slot()), *known);
                }
                Ok(Entry::Vacant(place)) => {
                    assert!(place.get(Tag(tag)).is_none());
                    let slot = place.insert(tag).slot();
                    assert_eq!(model.insert(name, (tag, slot)), None);
                }
                Err(_) => assert_eq!(model.len() + parked.len(), 6),
            },
            2 => {
                let gone = table
                    .occupied(Name(name))
                    .map(|found| found.into_inner().tag);
                assert_eq!(gone, model.remove(&name).map(|pair| pair.0));
            }
            3 => {
                if let Some((tag, slot)) = model.remove(&name) {
                    let gone = table.held(slot).map(|held| held.into_inner().tag);
                    assert_eq!(gone, Some(tag));
                    assert!(table.held(slot).is_none());
                    assert!(table.get(Tag(tag)).is_none());
                } else if let Some(spare) = table.spare() {
                    let slot = spare.slot();
                    let loose = spare.park(Node { name, tag }, tag as u8);
                    assert_eq!(loose.slot(), slot);
                    assert!(matches!(
                        Sight::lodged(&mut table, slot),
                        Some(Entry::Vacant((_, mark))) if mark == tag as u8
                    ));
                    parked.push((slot, name, tag));
                    assert!(table.get(Name(name)).is_none());
                    assert!(table.get(Tag(tag)).is_none());
                }
            }
            4 => {
                if let Some((tag, slot)) = model.remove(&name) {
                    let loose = if step % 2 == 0 {
                        table
                            .find(Name(name))
                            .expect("the table holds the same keys")
                            .unlink(tag as u8)
                    } else {
                        table
                            .held(slot)
                            .expect("the table lists the same slots")
                            .unlink(tag as u8)
                    };
                    assert_eq!((loose.get().tag, loose.slot()), (tag, slot));
                    assert!(matches!(
                        Sight::lodged(&mut table, slot),
                        Some(Entry::Vacant((_, mark))) if mark == tag as u8
                    ));
                    parked.push((slot, name, tag));
                    assert!(table.held(slot).is_none());
                    assert!(table.get(Tag(tag)).is_none());
                }
            }
            _ => {
                if let Some((slot, name, tag)) = parked.pop() {
                    let Some(Entry::Vacant((mut loose, mark))) = Sight::lodged(&mut table, slot)
                    else {
                        panic!("a parked slot is loose");
                    };
                    assert_eq!(loose.get_mut().name, name);
                    assert_eq!(mark, tag as u8);
                    loose.set(7);
                    let Some(Entry::Vacant((loose, mark))) = Sight::lodged(&mut table, slot) else {
                        panic!("a marked slot stays loose");
                    };
                    assert_eq!(mark, 7);
                    if step % 3 == 0 {
                        assert_eq!(loose.into_inner().tag, tag);
                        assert!(Sight::lodged(&mut table, slot).is_none());
                        continue;
                    }
                    match loose.entry(Name(name)) {
                        Entry::Occupied(other) => {
                            assert_eq!(model.get(&name).map(|pair| pair.1), Some(other.slot()));
                            let Some(Entry::Vacant((loose, mark))) =
                                Sight::lodged(&mut table, slot)
                            else {
                                panic!("a refused record stays parked");
                            };
                            assert_eq!((mark, loose.into_inner().tag), (7, tag));
                        }
                        Entry::Vacant(mut stay) => {
                            assert!(!model.contains_key(&name));
                            assert_eq!(stay.get_mut().tag, tag);
                            assert_eq!(stay.hash(), u64::from(Name(name).hash() as u32));
                            assert_eq!(stay.link().slot(), slot);
                            assert!(matches!(
                                Sight::lodged(&mut table, slot),
                                Some(Entry::Occupied(_))
                            ));
                            model.insert(name, (tag, slot));
                        }
                    }
                }
            }
        }
        for (name, (tag, slot)) in &model {
            assert_eq!(table.get(Name(*name)).map(|node| node.tag), Some(*tag));
            assert_eq!(table.get(Tag(*tag)).map(|node| node.name), Some(*name));
            let held = table.held(*slot).map(|held| held.detach().name);
            assert_eq!(held, Some(*name));
        }
        assert!(table.get(Name(99)).is_none());
    }
}

#[test]
fn linked_planes_checked() {
    let small = Cells::<[Option<linked::Link>; 4]>::new();
    assert!(linked::Table::with(Slots::<Node>::new(4), small, []).is_err());
    let wide = Cells::<[Option<linked::Link>; 8]>::new();
    assert!(linked::Table::with(Slots::<Node>::new(4), wide, []).is_ok());
}

#[test]
fn exact_rows() {
    let mut table: exact::Table<Lane, String> =
        exact::Table::try_new(Plan::fixed::<6>()).expect("a small table allocates");
    assert!(table.is_empty());
    assert!(matches!(
        table.entry(lane(7)),
        Err(exact::Refusal::Outside {
            index: 7,
            limit: 6,
            ..
        })
    ));
    assert_eq!(table.limit(), 6);
    match table.entry(lane(3)) {
        Ok(Entry::Vacant(blank)) => {
            assert_eq!(blank.key(), lane(3));
            let taken = blank.insert("three".to_string());
            assert_eq!(taken.key(), lane(3));
            assert_eq!(taken.get(), "three");
        }
        _ => panic!("the row starts vacant"),
    }
    match table.entry(lane(5)) {
        Ok(Entry::Vacant(mut blank)) => {
            blank.get_mut().write("five".to_string());
            let mut taken =
                exact::Slot::assume_init(unsafe { depot::raw::Proof::initialized(blank) });
            taken.get_mut().push('!');
            assert_eq!(taken.detach(), "five!");
        }
        _ => panic!("the row starts vacant"),
    }
    assert_eq!(table.len(), 2);
    assert_eq!(table.get(lane(5)).map(String::as_str), Some("five!"));
    assert!(table.get(lane(13)).is_none());
    assert!(table.get(lane(4)).is_none());
    assert_eq!(
        table.entry(lane(11)).err(),
        Some(exact::Refusal::Held {
            key: lane(11),
            stored: lane(3)
        })
    );
    let mut seen: Vec<&str> = table.values().map(String::as_str).collect();
    seen.sort_unstable();
    assert_eq!(seen, ["five!", "three"]);
    assert!(table.scan(iter::once(4)).is_none());
    assert!(table.scan(iter::once(9)).is_none());
    assert_eq!(
        table.scan(iter::once(3)).map(|row| row.key()),
        Some(lane(3))
    );
    let mut indices = 0..table.limit();
    let first = table.scan(&mut indices).expect("first occupied row");
    assert_eq!(first.into_inner(), "three");
    assert_eq!(indices, 4..6);
    assert_eq!(table.scan(&mut indices).map(|row| row.key()), Some(lane(5)));
    assert!(indices.is_empty());
    match table.entry(lane(5)) {
        Ok(Entry::Occupied(taken)) => {
            let mut blank = taken.into_uninit();
            assert_eq!(blank.key(), lane(5));
            let text = unsafe { blank.get_mut().assume_init_read() };
            assert_eq!(text, "five!");
        }
        _ => panic!("the row is taken"),
    }
    assert!(table.is_empty());
    assert!(table.get(lane(5)).is_none());
    for raw in [1, 2, 4] {
        match table.entry(lane(raw)) {
            Ok(Entry::Vacant(blank)) => {
                blank.insert(raw.to_string());
            }
            _ => panic!("the row is vacant again"),
        }
    }
    assert_eq!(table.len(), 3);
    table.clear();
    assert!(table.is_empty());
    assert_eq!(table.values().count(), 0);
    assert!(matches!(table.entry(lane(2)), Ok(Entry::Vacant(_))));
}

fn turn<F: Store<Option<Item>>>(ring: &mut Ring<Item, F, [Option<Item>; 16]>, seed: u64) {
    let mut rng = Lcg::new(seed);
    let mut model = HashMap::new();
    for step in 0..60_000u64 {
        let id = rng.upper() % 40;
        match rng.upper() % 4 {
            0 => match ring.entry(Id(id)) {
                Ok(Entry::Vacant(place)) => {
                    assert_eq!(place.key().0, id);
                    assert_eq!(place.insert(step).get().id, id);
                    assert_eq!(model.insert(id, step), None);
                }
                Ok(Entry::Occupied(mut found)) => {
                    assert_eq!(model.insert(id, step), Some(found.get().body));
                    found.get_mut().body = step;
                }
                Err(_) => {
                    assert!(!model.contains_key(&id));
                    assert_eq!(ring.rest().len(), ring.rest().limit());
                }
            },
            1 => assert_eq!(ring.remove(Id(id)).map(|item| item.body), model.remove(&id)),
            2 => {
                let gone = ring.occupied(Id(id)).map(|found| found.into_inner().body);
                assert_eq!(gone, model.remove(&id));
            }
            _ => {
                if let Some(item) = ring.get_mut(Id(id)) {
                    item.body += 1;
                    *model.get_mut(&id).expect("the model holds the same keys") += 1;
                }
            }
        }
        assert_eq!(ring.len(), model.len());
        assert_eq!(ring.is_empty(), model.is_empty());
        assert_eq!(
            ring.get(Id(id)).map(|item| item.body),
            model.get(&id).copied()
        );
    }
    assert!(ring.rest_mut().get(Id(99)).is_none());
}

#[test]
fn ring_matches_model() {
    let mut fixed = Ring::new(Cells::<[Option<Item>; 8]>::new(), inline::Table::new());
    turn(&mut fixed, 41);
    let front = Cells::<Fixed<Option<Item>, 8>>::try_fixed().expect("a small front allocates");
    let mut boxed = Ring::new(front, inline::Table::new());
    turn(&mut boxed, 43);
}

#[test]
fn unlink_link_keep_seats() {
    region::Seed::scope(&mut (), |seed, _| {
        let mut table = linked::Table::with(
            Slots::<Node>::new(6),
            Cells::<[Option<linked::Link>; 16]>::new(),
            [Cells::new()],
        )
        .expect("planes exceed the pool");
        for (name, tag) in [(10, 13), (7, 16)] {
            let Ok(Entry::Vacant(place)) = table.entry(Name(name)) else {
                unreachable!("vacant")
            };
            place.insert(tag);
        }
        let row = table.find(Name(7)).expect("listed");
        let slot = row.slot();
        assert_eq!(row.unlink(3).link().slot(), slot);
        let mut table = table.brand(seed.token());
        let first = table
            .occupied(Name(10))
            .expect("first row")
            .seat(NonZero::<u32>::MIN)
            .expect("first seat");
        let seat = table
            .occupied(Name(7))
            .expect("relisted row")
            .seat(NonZero::<u32>::MIN)
            .expect("second seat");
        assert_eq!(table.seats(&seat), 1);
        assert_eq!(table.leave(first).map(|node| node.name), Some(10));
        assert_eq!(table.seats(&seat), 1);
        let mut row = table.occupied(Name(7)).expect("shifted row");
        assert_eq!((row.slot(), row.get().tag), (slot, 16));
        assert!(row.seat(NonZero::<u32>::MIN).is_none());
        assert_eq!(table.get(Tag(16)).map(|node| node.name), Some(7));
        assert_eq!(table.leave(seat).map(|node| node.name), Some(7));
        assert!(table.get(Name(7)).is_none());
        assert!(table.get(Tag(16)).is_none());
    });
}
