pub mod common;

use common::{
    Counted, Owner,
    depot::map::{Odd, Select},
};
use o3::depot::map::{
    Entry, Plan,
    keyed::{
        Cells, inline,
        pool::{Sided, Sight, fifo::Queued},
        raw::Parked,
        spool::{Spool, Tie},
    },
};
use std::cell::Cell;

type Seat = Option<Tie<Odd>>;
type Table<'a> = Spool<Sided<Queued<Owner<'a>, Option<char>>, usize>, Odd, [Seat; 4], [Seat; 8]>;

#[test]
fn parks_and_reuses() {
    let plan = Plan::fixed::<4>();
    let rows = Sided::try_new(plan, 0).expect("rows");
    let drops = Cell::new(Some(0));
    let mut table: Table<'_> = Spool::new(rows, Cells::new(), inline::Table::new());
    for id in 0..4 {
        let free = table
            .entry(Odd::nth(id))
            .expect("capacity")
            .vacant()
            .expect("new");
        let mut held = free.insert(Owner {
            drops: Counted(&drops),
            value: id as usize,
        });
        *held.split().1 += 1;
        Queued::push_back(&mut held);
    }
    let mut first = table.occupied(Odd::nth(0)).expect("first");
    Queued::push_back(&mut first);
    let next = Some(first.slot());
    let parked = table
        .occupied(Odd::nth(1))
        .expect("second")
        .unlink((Some('a'), next))
        .slot();
    assert!(table.entry(Odd::nth(4)).is_err());
    assert_eq!(table.pool().pool.len(), plan.capacity());
    *table.occupied(Odd::nth(3)).expect("fourth").detach() = Owner {
        drops: Counted(&drops),
        value: 9,
    };
    let Some(Entry::Vacant((mut loose, mark))) = Sight::lodged(&mut table, parked) else {
        panic!("parked");
    };
    assert_eq!((loose.get().value, mark), (1, (Some('a'), next)));
    loose.set((None, None));
    let mut rows = Parked::from(loose);
    let (loose, mark) = rows.get_mut(parked).expect("held");
    assert_eq!(mark, (None, None));
    Queued::retire(loose);
    let free = table
        .entry(Odd::nth(4))
        .expect("freed")
        .vacant()
        .expect("new");
    assert_eq!(free.slot(), parked);
    Queued::push_back(&mut free.insert(Owner {
        drops: Counted(&drops),
        value: 4,
    }));
    let mut first = table.pop_front().expect("first wake");
    assert_eq!(first.get().value, 0);
    Queued::push_back(&mut first);
    assert_eq!(table.remove(Odd::nth(0)).expect("tail").value, 0);
    table.occupied(Odd::nth(2)).expect("head").discard();
    let next = table.pop_front().expect("next");
    assert_eq!(next.get().value, 9);
    next.unlink((None, None));
    assert_eq!(table.pop_front().expect("recycled").get().value, 4);
    assert!(table.pop_front().is_none());
    assert_eq!(table.pool().side, 4);
    assert_eq!(drops.get(), Some(4));
    drop(table);
    assert_eq!(drops.get(), Some(6));
}
