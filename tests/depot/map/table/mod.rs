mod set;

use std::{iter, num::NonZero, rc::Rc};

use crate::common::depot::{
    map::{Id, Record, Select, Tag},
    model::Lcg,
};
use o3::depot::map::{
    Entry, Plan,
    keyed::{
        Cells, Dense, Fixed, Slab, Store, exact, inline, linked,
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
type Node = Record<u64, 3>;
type Guest = Record<(), 3>;
type Links = Box<[Option<linked::Link>]>;
type Nodes = linked::Table<Slab<Node, (), { u32::MAX }, false, u8>, Links, (), 1>;

fn sit<'id>(
    table: &mut linked::Table<Slab<Guest, (), 1, true>, Links, region::Identity<'id>>,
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
        let mut table = linked::Table::try_new(Plan::fixed::<2>())
            .expect("room")
            .brand(seed.token());
        let first = sit(&mut table, 7).expect("room for one guest");
        let again = sit(&mut table, 7).expect("the same guest sits twice");
        let other = sit(&mut table, 10).expect("room for a second guest");
        assert!(sit(&mut table, 13).is_none());
        assert!(sit(&mut table, 7).is_none());
        assert!(table.leave(first).is_none());
        assert_eq!(table.leave(other).map(|guest| guest.id), Some(10));
        assert!(table.get(Id(10)).is_none());
        assert!(table.get(Id(7)).is_some());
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

fn insert<A: inline::Account>(
    entry: Entry<inline::Occupied<'_, Item, A>, inline::Vacant<'_, Item, Id, A>>,
    id: u64,
    body: u64,
    expected: &mut Option<u64>,
) -> usize {
    let previous = expected.replace(body);
    match entry {
        Entry::Occupied(mut found) => {
            assert_eq!(previous, Some(found.get().body));
            found.get_mut().body = body;
            0
        }
        Entry::Vacant(place) => {
            assert!(previous.is_none());
            assert_eq!(place.key().0, id);
            assert_eq!(place.insert(body).get(), &Item { id, body });
            1
        }
    }
}

fn drive<S: Store<Option<Item>>>(table: &mut inline::Table<Item, S>, seed: u64) {
    let mut rng = Lcg::new(seed);
    let mut model = [None; 23];
    let mut len = 0;
    for step in 0..40_000u64 {
        let id = rng.upper() % model.len() as u64;
        let expected = &mut model[id as usize];
        match rng.upper() % 5 {
            0 | 1 => match table.entry(Id(id)) {
                Ok(entry) => len += insert(entry, id, step, expected),
                Err(_) => {
                    assert_eq!(len, table.limit());
                    assert!(expected.is_none());
                }
            },
            op @ (2 | 3) => {
                let gone = if op == 2 {
                    table.remove(Id(id))
                } else {
                    table.occupied(Id(id)).map(inline::Occupied::into_inner)
                };
                len -= usize::from(expected.is_some());
                assert_eq!(gone.map(|item| item.body), expected.take());
            }
            _ => {
                if let Some(item) = table.get_mut(Id(id)) {
                    item.body += 1;
                    *expected.as_mut().expect("listed") += 1;
                }
            }
        }
        assert_eq!(table.len(), len);
        assert_eq!(table.is_empty(), len == 0);
        assert_eq!(table.get(Id(id)).map(|item| item.body), *expected);
    }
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
    let mut model = [None; 23];
    let mut len = 0;
    for step in 0..40_000u64 {
        let id = rng.upper() % model.len() as u64;
        let expected = &mut model[id as usize];
        let mut plane = unsafe { rows.as_mut_slice().adopt() };
        match rng.upper() % 4 {
            0 | 1 => match plane.entry(Id(id)) {
                Entry::Vacant(_) if len == 15 => assert!(expected.is_none()),
                entry => len += insert(entry, id, step, expected),
            },
            _ => {
                let gone = plane.remove(Id(id)).map(|item| item.body);
                len -= usize::from(expected.is_some());
                assert_eq!(gone, expected.take());
            }
        }
        assert_eq!(rows.iter().flatten().count(), len);
        for (id, row) in model.iter().enumerate() {
            if let Some(body) = row {
                assert_eq!(newest(&rows, id as u64), Some(*body));
            }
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
    fn check<const HOMES: u64, const LIMIT: usize, const KEYS: usize, const PUSH: bool>(
        seed: u64,
        steps: u64,
    ) {
        let mut rng = Lcg::new(seed);
        let mut table =
            linked::Table::<Dense<Record<u64, HOMES>>, Links>::try_new(Plan::fixed::<LIMIT>())
                .expect("dense rows");
        let mut model = [None; KEYS];
        let mut len = 0;
        for step in 0..steps {
            let id = rng.upper() % KEYS as u64;
            let expected = &mut model[id as usize];
            match (PUSH, rng.upper() % if PUSH { 4 } else { 5 }) {
                (true, 2) | (false, 0) => {
                    let gone = table.occupied(Id(id)).map(|found| found.into_inner().body);
                    assert_eq!(gone, expected.take());
                }
                (false, 1) => assert_eq!(table.spare().is_some(), len < LIMIT),
                (true, 3) => {
                    if expected.is_some() {
                        continue;
                    }
                    if let Some(spare) = table.spare() {
                        let place = spare.entry(Id(id)).vacant().expect("new");
                        let slot = place.push(Record { id, body: step }).slot();
                        let held = table.held(slot).expect("listed");
                        assert_eq!((held.slot(), held.get().id), (slot, id));
                        *expected = Some(step);
                    } else {
                        assert_eq!(len, LIMIT);
                    }
                }
                _ => match table.entry(Id(id)) {
                    Ok(Entry::Occupied(mut found)) => {
                        assert_eq!(expected.replace(step), Some(found.get().body));
                        found.get_mut().body = step;
                    }
                    Ok(Entry::Vacant(place)) => {
                        let slot = place.slot();
                        assert_eq!(place.insert(step).slot(), slot);
                        assert!(expected.replace(step).is_none());
                    }
                    Err(_) => assert!(len == LIMIT && expected.is_none()),
                },
            }
            len = 0;
            for (id, row) in model.iter().enumerate() {
                if let Some(body) = row {
                    len += 1;
                    assert_eq!(table.get(Id(id as u64)).map(|row| row.body), Some(*body));
                }
            }
            assert_eq!(table.pool().rows().len(), len);
        }
    }

    check::<5, 9, 23, false>(41, 80_000);
    check::<3, 12, 31, true>(11, 60_000);
}

#[test]
fn two_boxed_planes() {
    let mut table = linked::Table::<Dense<Node>, Links, (), 1>::try_new(Plan::fixed::<4>())
        .expect("dense rows");
    for name in 0..4u64 {
        table
            .entry(Id(name))
            .expect("room")
            .vacant()
            .expect("new")
            .insert(40 + name);
    }
    assert!(table.spare().is_none());
    for (tag, name) in [(42, 2), (41, 1)] {
        assert_eq!(table.get(Tag(tag)).map(|node| node.id), Some(name));
    }
    let gone = table.occupied(Id(1)).map(|found| found.into_inner().body);
    assert_eq!(gone, Some(41));
    assert!(table.get(Tag(41)).is_none());
    assert!(table.get(Id(1)).is_none());
    assert_eq!(table.get(Id(3)).map(|node| node.body), Some(43));
}

#[test]
fn two_indexes_stay_in_step() {
    let mut rng = Lcg::new(29);
    let mut table = Nodes::try_new(Plan::fixed::<6>()).expect("room");
    let mut model = [None; 17];
    let mut len = 0;
    let mut parked = Vec::with_capacity(6);
    for step in 0..60_000u64 {
        let name = rng.upper() % model.len() as u64;
        let index = name as usize;
        let tag = 100 + step;
        match rng.upper() % 6 {
            0 | 1 => match table.entry(Id(name)) {
                Ok(Entry::Occupied(found)) => {
                    assert_eq!(Some((found.get().body, found.slot())), model[index]);
                }
                Ok(Entry::Vacant(place)) => {
                    assert!(place.get(Tag(tag)).is_none());
                    let slot = place.insert(tag).slot();
                    assert!(model[index].replace((tag, slot)).is_none());
                }
                Err(_) => assert_eq!(len + parked.len(), 6),
            },
            2 => {
                let gone = table
                    .occupied(Id(name))
                    .map(|found| found.into_inner().body);
                assert_eq!(gone, model[index].take().map(|pair| pair.0));
            }
            3 => {
                if let Some((tag, slot)) = model[index].take() {
                    let gone = table.held(slot).map(|held| held.into_inner().body);
                    assert_eq!(gone, Some(tag));
                    assert!(table.held(slot).is_none());
                    assert!(table.get(Tag(tag)).is_none());
                } else if let Some(spare) = table.spare() {
                    let loose = spare.park(
                        Node {
                            id: name,
                            body: tag,
                        },
                        tag as u8,
                    );
                    let slot = loose.slot();
                    assert!(matches!(
                        Sight::lodged(&mut table, slot),
                        Some(Entry::Vacant((_, mark))) if mark == tag as u8
                    ));
                    parked.push((slot, name, tag));
                    assert!(table.get(Id(name)).is_none());
                    assert!(table.get(Tag(tag)).is_none());
                }
            }
            4 => {
                if let Some((tag, slot)) = model[index].take() {
                    let loose = if step % 2 == 0 {
                        table.find(Id(name)).expect("listed").unlink(tag as u8)
                    } else {
                        table
                            .held(slot)
                            .expect("the table lists the same slots")
                            .unlink(tag as u8)
                    };
                    assert_eq!((loose.get().body, loose.slot()), (tag, slot));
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
                    assert_eq!(loose.get_mut().id, name);
                    assert_eq!(mark, tag as u8);
                    loose.set(7);
                    let Some(Entry::Vacant((loose, mark))) = Sight::lodged(&mut table, slot) else {
                        panic!("a marked slot stays loose");
                    };
                    assert_eq!(mark, 7);
                    if step % 3 == 0 {
                        assert_eq!(loose.into_inner().body, tag);
                        assert!(Sight::lodged(&mut table, slot).is_none());
                        continue;
                    }
                    let row = &mut model[name as usize];
                    match loose.entry(Id(name)) {
                        Entry::Occupied(other) => {
                            assert_eq!(row.map(|pair| pair.1), Some(other.slot()));
                            let Some(Entry::Vacant((loose, mark))) =
                                Sight::lodged(&mut table, slot)
                            else {
                                panic!("a refused record stays parked");
                            };
                            assert_eq!((mark, loose.into_inner().body), (7, tag));
                        }
                        Entry::Vacant(mut stay) => {
                            assert!(row.is_none());
                            assert_eq!(stay.get_mut().body, tag);
                            assert_eq!(stay.link().slot(), slot);
                            assert!(matches!(
                                Sight::lodged(&mut table, slot),
                                Some(Entry::Occupied(_))
                            ));
                            *row = Some((tag, slot));
                        }
                    }
                }
            }
        }
        len = 0;
        for (index, &row) in model.iter().enumerate() {
            if let Some((tag, slot)) = row {
                let name = index as u64;
                len += 1;
                assert_eq!(table.get(Id(name)).map(|node| node.body), Some(tag));
                assert_eq!(table.get(Tag(tag)).map(|node| node.id), Some(name));
                assert_eq!(table.held(slot).map(|held| held.detach().id), Some(name));
            }
        }
        assert!(table.get(Id(99)).is_none());
    }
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
    let mut model = [None; 40];
    let mut len = 0;
    for step in 0..60_000u64 {
        let id = rng.upper() % model.len() as u64;
        let expected = &mut model[id as usize];
        match rng.upper() % 4 {
            0 => match ring.entry(Id(id)) {
                Ok(entry) => len += insert(entry, id, step, expected),
                Err(_) => {
                    assert!(expected.is_none());
                    assert_eq!(ring.rest().len(), ring.rest().limit());
                }
            },
            op @ (1 | 2) => {
                let gone = if op == 1 {
                    ring.remove(Id(id))
                } else {
                    ring.occupied(Id(id)).map(inline::Occupied::into_inner)
                };
                len -= usize::from(expected.is_some());
                assert_eq!(gone.map(|item| item.body), expected.take());
            }
            _ => {
                if let Some(item) = ring.get_mut(Id(id)) {
                    item.body += 1;
                    *expected.as_mut().expect("listed") += 1;
                }
            }
        }
        assert_eq!(ring.len(), len);
        assert_eq!(ring.is_empty(), len == 0);
        assert_eq!(ring.get(Id(id)).map(|item| item.body), *expected);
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
        let mut table = Nodes::try_new(Plan::fixed::<6>()).expect("room");
        for (name, tag) in [(10, 13), (7, 16)] {
            let Ok(Entry::Vacant(place)) = table.entry(Id(name)) else {
                unreachable!("vacant")
            };
            place.insert(tag);
        }
        let first = table.occupied(Id(10)).expect("listed");
        let id = first.slot();
        first.unlink(5).body = 19;
        assert!(table.get(Id(10)).is_none());
        let Some(Entry::Vacant((loose, 5))) = Sight::lodged(&mut table, id) else {
            unreachable!("parked")
        };
        assert_eq!(loose.link().slot(), id);
        assert_eq!(table.get(Tag(19)).map(|node| node.id), Some(10));
        let row = table.find(Id(7)).expect("listed");
        let slot = row.slot();
        assert_eq!(row.unlink(3).link().slot(), slot);
        let mut table = table.brand(seed.token());
        let first = table
            .occupied(Id(10))
            .expect("first row")
            .seat(NonZero::<u32>::MIN)
            .expect("first seat");
        let seat = table
            .occupied(Id(7))
            .expect("relisted row")
            .seat(NonZero::<u32>::MIN)
            .expect("second seat");
        assert_eq!(table.leave(first).map(|node| node.id), Some(10));
        let mut row = table.occupied(Id(7)).expect("shifted row");
        assert_eq!((row.slot(), row.get().body), (slot, 16));
        assert!(row.seat(NonZero::<u32>::MIN).is_none());
        assert_eq!(table.get(Tag(16)).map(|node| node.id), Some(7));
        assert_eq!(table.leave(seat).map(|node| node.id), Some(7));
        assert!(table.get(Id(7)).is_none());
        assert!(table.get(Tag(16)).is_none());
    });
}
