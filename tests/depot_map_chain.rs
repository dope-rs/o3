pub mod common;

use std::{collections::HashMap, num::NonZero};

use common::depot::model::Lcg;
use o3::{
    base::{cell::region, num::bounded},
    depot::map::{
        Entry, Plan,
        keyed::{
            self, Cells, Chain, Grip, inline,
            pool::{Owner as _, Planned as _, Sight},
            ring,
            spool::{self, Spool, scope},
        },
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Id(u64);

impl ring::Serial for Id {
    fn ordinal(self) -> u64 {
        self.0
    }
}

impl keyed::Cell for Id {
    fn home(&self) -> u64 {
        self.0.wrapping_add(self.0 >> 3)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Row {
    id: Id,
    value: u64,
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
        let mut stale = Vec::new();
        let mut rng = Lcg::new(rows as u64 * 77 + front as u64);
        let mut retired = 0usize;
        for step in 0..40_000u64 {
            let id = Id(rng.upper() % span);
            match rng.upper() % 8 {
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
                action @ (3 | 4 | 6) => {
                    let removed = model.remove(&id);
                    if let Some((grip, _)) = removed {
                        retired += usize::from(is_last(grip));
                        stale.push(grip);
                    }
                    if action == 4 {
                        if let Some((grip, _)) = removed {
                            let held = Sight::exact(&mut table, grip).expect("current");
                            assert_eq!(held.get().id, id);
                            held.discard();
                        }
                    } else {
                        let got = if action == 3 {
                            table.occupied(id).map(|held| held.into_inner())
                        } else {
                            table.remove(id)
                        };
                        assert_eq!(got, removed.map(|(_, value)| Row { id, value }));
                    }
                }
                5 => {
                    if let Some(&(grip, value)) = model.get(&id) {
                        let slot =
                            NonZero::new(grip.raw().get() as u32).expect("a grip names a slot");
                        let held = table.held(slot).expect("listed");
                        assert_eq!(held.get().value, value);
                    }
                }
                _ => {
                    if let Some(grip) = stale.pop() {
                        assert!(Sight::exact(&mut table, grip).is_none());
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

fn stage<'s, 'id>(
    scope: &'s mut scope::Scope<'_, 'id, Table>,
    id: Id,
) -> scope::Staged<'s, 'id, Pool, Id, Box<[Cell]>, Box<[Cell]>> {
    let Ok(Entry::Vacant(free)) = scope.entry(id) else {
        panic!("vacant")
    };
    free.insert(Row {
        id,
        value: id.0 * 10,
    })
}

#[test]
fn scoped() {
    let mut table = table(8, 2);
    let key = region::Seed::scope(&mut table, |seed, core| {
        let mut scope = scope::Scope::new(core, seed);
        let (lease, _) = stage(&mut scope, Id(1)).publish();
        let (other, fresh) = stage(&mut scope, Id(3)).publish();
        let staged = stage(&mut scope, Id(5));
        assert_eq!(
            staged.into_inner(),
            Row {
                id: Id(5),
                value: 50
            }
        );
        assert!(scope.find(Id(5)).is_none());
        scope.get_mut(&lease).value += 1;
        assert_eq!(scope.get(&other).value, 30);
        assert_eq!(
            scope.find(Id(3)).map(|found| found.slot()),
            Some(other.slot())
        );
        let Ok(Entry::Occupied(again)) = scope.entry(Id(1)) else {
            panic!("occupied expected");
        };
        assert_eq!(again.slot(), lease.slot());
        let key = scope.key(&lease);
        assert_eq!(
            scope.exact(key).map(|found| found.slot()),
            Some(lease.slot())
        );
        let mut retire = scope.retire();
        assert_eq!(
            retire.occupied(fresh).into_inner(),
            Row {
                id: Id(3),
                value: 30
            }
        );
        key
    });
    assert_eq!(table.get(Id(1)).map(|row| row.value), Some(11));
    assert!(table.get(Id(3)).is_none());
    assert_eq!(table.found(Id(1)).map(|pair| pair.0), Some(key));
    assert_eq!(table.pool().spare(), 7);
}

#[test]
fn compact_growth() {
    use o3::{
        base::num::Generation,
        depot::{
            arena::slab::external::Key,
            capacity::{Count, Reason},
            queue::links::Index,
        },
    };

    use std::cell::{Ref, RefCell};

    type Rows<'a> = keyed::Compact<(Index, Ref<'a, ()>), Generation<1>, ()>;
    let kept = RefCell::new(());
    let freed = RefCell::new(());
    let two = Count::new(2);
    let three = Count::new(3);
    let four = Count::new(4);
    let floor = NonZero::<u32>::MIN;
    let mut groups = Rows::try_new(two).expect("initial groups");
    let mut nodes = Rows::empty();
    let first = groups.vacant().expect("abandon").index();
    let row = groups.vacant().expect("first").insert(kept.borrow());
    assert_eq!(row.get().0, first);
    let live = row.key();
    let hole = row
        .release()
        .vacant()
        .expect("second")
        .insert(freed.borrow());
    let old = hole.key();
    drop(hole.remove());
    assert!(freed.try_borrow_mut().is_ok());
    let pending = groups
        .try_grow(three, four, floor)
        .expect("group room")
        .expect("new block");
    assert!(matches!(
        nodes.try_grow(three, two, floor),
        Err(Reason::Full)
    ));
    drop(pending);
    assert_eq!(groups.capacity(), two);
    assert_eq!(nodes.capacity(), Count::EMPTY);
    let pending = groups
        .try_grow(three, four, floor)
        .expect("group retry")
        .expect("new groups");
    let ready = nodes
        .try_grow(three, three, floor)
        .expect("node retry")
        .expect("new nodes");
    pending.commit();
    ready.commit();
    assert_eq!(groups.available(), three);
    assert_eq!(nodes.available(), three);
    assert!(matches!(
        nodes.try_grow(three, two, floor),
        Err(Reason::Full)
    ));
    assert!(nodes.try_grow(three, three, floor).expect("room").is_none());

    assert_eq!(groups.get(live).expect("relocated").0, first);
    assert!(groups.get(Key::new(u32::MAX, live.generation())).is_none());
    let hole = groups.vacant().expect("hole");
    assert_eq!(hole.index().raw(), old.index());
    let last = hole.insert(freed.borrow()).key();
    let Err(owner) = groups.occupied(old) else {
        panic!("stale");
    };
    let Ok(row) = owner.occupied(last) else {
        panic!("reused");
    };
    let owner = row.discard();
    assert!(freed.try_borrow_mut().is_ok());
    assert!(owner.get(last).is_none());
    assert_eq!(owner.available(), two);
    assert_ne!(owner.vacant().expect("virgin").index().raw(), last.index());
    assert!(kept.try_borrow_mut().is_err());
    drop(groups);
    assert!(kept.try_borrow_mut().is_ok());
}
