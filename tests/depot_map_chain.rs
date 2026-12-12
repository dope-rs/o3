use std::{collections::HashMap, num::NonZero};

use o3::{
    base::{cell::region, num::bounded},
    depot::map::{
        Entry, Plan,
        keyed::{
            Cells, Chain, Grip, inline,
            pool::{Held, Planned as _},
            spool::{self, Spool, scope},
        },
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Id(u64);

impl spool::Stamp for Id {
    fn ordinal(self) -> u64 {
        self.0
    }

    fn hash(self) -> u64 {
        self.0.wrapping_add(self.0 >> 3)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Row {
    id: Id,
    value: u64,
}

impl spool::Tied<Id> for Row {
    fn stamp(&self) -> Id {
        self.id
    }
}

const MAX: u32 = 5;

type Pool = Chain<Row, MAX>;
type Cell = Option<spool::Tie<Id>>;
type Table = Spool<Pool, Id, Box<[Cell]>, Box<[Cell]>>;

fn plan(count: usize) -> Plan {
    Plan::from_bounded(bounded::raw::U32::<0, 4096>::clamp(count))
}

fn table(rows: usize, front: usize) -> Table {
    Spool::new(
        Pool::try_new(plan(rows)).expect("memory"),
        Cells::try_new(plan(front)).expect("memory"),
        inline::Table::try_new(plan(rows)).expect("memory"),
    )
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

fn is_last(grip: Grip<MAX>) -> bool {
    (grip.raw().get() >> 32) as u32 == MAX
}

fn check(table: &Table, model: &HashMap<Id, (Grip<MAX>, u64)>, rows: usize, retired: usize) {
    assert_eq!(table.pool().spare(), rows - model.len() - retired);
    for (&id, &(grip, value)) in model {
        let (key, row) = table.found(id).expect("listed");
        assert_eq!(key, grip);
        assert_eq!(row, &Row { id, value });
        assert_eq!(table.get(id).map(|row| row.value), Some(value));
    }
}

#[test]
fn model() {
    for (rows, front, span) in [(16, 4, 40u64), (64, 8, 100), (8, 64, 12), (32, 2, 48)] {
        let mut table = table(rows, front);
        let mut model: HashMap<Id, (Grip<MAX>, u64)> = HashMap::new();
        let mut stale: Vec<(Grip<MAX>, Id)> = Vec::new();
        let mut rng = Rng(rows as u64 * 77 + front as u64);
        let mut retired = 0usize;
        for step in 0..40_000u64 {
            let id = Id(rng.next() % span);
            match rng.next() % 8 {
                0..=2 => match table.entry(id) {
                    Ok(Entry::Occupied(mut held)) => {
                        let (grip, value) = model[&id];
                        assert_eq!(held.key(), grip);
                        assert_eq!(held.get().value, value);
                        held.get_mut().value = step;
                        model.insert(id, (grip, step));
                    }
                    Ok(Entry::Vacant(free)) => {
                        assert!(!model.contains_key(&id));
                        assert_eq!(free.key(), id);
                        let slot = free.slot();
                        let held = free.insert(Row { id, value: step });
                        assert_eq!(held.slot(), slot);
                        model.insert(id, (held.key(), step));
                    }
                    Err(_) => {
                        assert!(!model.contains_key(&id));
                        assert_eq!(table.pool().spare(), 0);
                    }
                },
                3 => match table.occupied(id) {
                    Some(held) => {
                        let (grip, value) = model.remove(&id).expect("model");
                        retired += usize::from(is_last(grip));
                        stale.push((grip, id));
                        assert_eq!(held.into_inner(), Row { id, value });
                    }
                    None => assert!(!model.contains_key(&id)),
                },
                4 => {
                    if let Some(&(grip, _)) = model.get(&id) {
                        let held = Held::exact(&mut table, grip).expect("the handle is current");
                        assert_eq!(held.get().id, id);
                        retired += usize::from(is_last(grip));
                        held.discard();
                        model.remove(&id);
                        stale.push((grip, id));
                    }
                }
                5 => {
                    if let Some(&(grip, value)) = model.get(&id) {
                        let slot = NonZero::new(grip.raw().get() as u32).expect("a grip names a slot");
                        let held = table.held(slot).expect("listed");
                        assert_eq!(held.get().value, value);
                    }
                }
                6 => {
                    let got = table.remove(id);
                    match model.remove(&id) {
                        Some((grip, value)) => {
                            retired += usize::from(is_last(grip));
                            stale.push((grip, id));
                            assert_eq!(got, Some(Row { id, value }));
                        }
                        None => assert_eq!(got, None),
                    }
                }
                _ => {
                    if let Some((grip, _)) = stale.pop() {
                        assert!(Held::exact(&mut table, grip).is_none());
                    }
                    assert_eq!(table.slot(id).is_some(), model.contains_key(&id));
                }
            }
            if step % 64 == 0 {
                check(&table, &model, rows, retired);
            }
        }
        check(&table, &model, rows, retired);
        let ids: Vec<Id> = model.keys().copied().collect();
        for id in ids {
            table.occupied(id).expect("listed").discard();
        }
        for id in 0..span {
            assert!(table.slot(Id(id)).is_none());
        }
    }
}

#[test]
fn scoped() {
    let mut table = table(8, 2);
    let key = region::Seed::scope(&mut table, |seed, core| {
        let mut scope = scope::Scope::new(core, seed);
        let Ok(Entry::Vacant(free)) = scope.entry(Id(1)) else {
            panic!("vacant expected");
        };
        let (lease, _) = free.insert(Row { id: Id(1), value: 10 }).publish();
        let Ok(Entry::Vacant(free)) = scope.entry(Id(3)) else {
            panic!("vacant expected");
        };
        let (other, fresh) = free.insert(Row { id: Id(3), value: 30 }).publish();
        let Ok(Entry::Vacant(free)) = scope.entry(Id(5)) else {
            panic!("vacant expected");
        };
        let staged = free.insert(Row { id: Id(5), value: 50 });
        assert_eq!(staged.into_inner(), Row { id: Id(5), value: 50 });
        assert!(scope.find(Id(5)).is_none());
        scope.get_mut(&lease).value += 1;
        assert_eq!(scope.get(&other).value, 30);
        assert_eq!(scope.find(Id(3)).map(|found| found.slot()), Some(other.slot()));
        let Ok(Entry::Occupied(again)) = scope.entry(Id(1)) else {
            panic!("occupied expected");
        };
        assert_eq!(again.slot(), lease.slot());
        let key = scope.key(&lease);
        assert_eq!(scope.exact(key).map(|found| found.slot()), Some(lease.slot()));
        let mut retire = scope.retire();
        assert_eq!(retire.occupied(fresh).into_inner(), Row { id: Id(3), value: 30 });
        key
    });
    assert_eq!(table.get(Id(1)).map(|row| row.value), Some(11));
    assert!(table.get(Id(3)).is_none());
    assert_eq!(table.found(Id(1)).map(|pair| pair.0), Some(key));
    assert_eq!(table.pool().spare(), 7);
}
