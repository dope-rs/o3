pub mod common;

use std::{cell::Cell, num::NonZero, ptr};

use common::alloc::{Header, tail::Tail};
use o3::{
    alloc::{Global, tail},
    base::{
        cell::region,
        num::{Epoch, bounded},
    },
    depot::{
        Bounds,
        arena::{
            linked::row,
            pool::recycle,
            slab::{
                external::{Exclusive, errors::Lookup},
                sibling::{Column, Pending, Permits, States, Table},
            },
        },
        array,
        capacity::Count,
        queue::{indexed::fifo, pool, pool::fair::credit, resident::fifo::Grants},
    },
    mem,
};

#[test]
fn selects_siblings() {
    let count = Count::new(2);
    let mut block = tail::Plan::<Header, u16>::fixed::<3>()
        .try_allocate()
        .expect("credits")
        .repeat(Header(7), 5);
    block.as_mut_slice()[1] = 6;
    let view = tail::raw::View::new(&block);
    let prefix = tail::raw::Portion::try_new(view, NonZero::<u32>::MIN.saturating_add(1))
        .expect("admitted credits");
    let retired = Cell::new(0);
    let lease = mem::Lease::new(Tail(&retired), prefix);
    let queue = fifo::List::<(), bounded::raw::U32<0, 1>>::try_new(2).expect("queue");
    let cells = Global.try_blank::<u8>(2).expect("cells");
    let events =
        pool::Lanes::<u8>::try_new(pool::Plan::new(3, 2).expect("two lanes")).expect("events");
    let slots = Exclusive::<u8, Epoch, (), 2>::try_new(count).expect("slab");
    let mut table = Table::new(slots)
        .try_pair((queue, (cells, (events, lease))))
        .expect("columns");
    let access = table.occupied_at(1).err().expect("vacant");
    let (vacant, row) = access.try_except(0..2, 0).expect("second row").reserve();
    let key = vacant.key();
    let (mut work, columns) = row.split();
    assert_eq!(work.entry().index().raw(), 1);
    let (cell, pair) = columns.split();
    *cell.slot() = 4;
    let (events, credit) = pair.split();
    events
        .lane()
        .try_extend(&mut array::Vec::from([2, 3]).into_iter())
        .expect("two events");
    let (_, credit) = credit.lease().portion();
    assert!(ptr::eq(credit, &view.as_slice()[1]));
    vacant.stage(8).publish();
    work.entry().schedule::<true>(());
    let mut first = table.pop().expect("queued");
    *first.get_mut() = 9;
    let (entry, row) = first.finish(true).pop().expect("retry").into_row();
    assert_eq!(entry.key(), key);
    let (mut work, columns) = row.split();
    let (cell, pair) = columns.split();
    assert_eq!(*cell.slot(), 4);
    assert_eq!(pair.split().0.lane().pop_front(), Some(2));
    work.entry().schedule::<true>(());
    assert_eq!(entry.remove(), 9);
    assert!(table.pop().is_none());
    let (reused, _) = table.try_grant_in(1..2).expect("reuse").reserve();
    let next = reused.key();
    reused.stage(10).publish();
    assert!(
        matches!(table.try_occupied(key), Err(Lookup::Generation { actual, .. }) if actual == next.generation())
    );
    let (entry, row) = table.try_occupied(next).expect("current");
    assert_eq!(*entry.get(), 10);
    drop(entry);
    assert_eq!(
        row.split().1.split().1.split().0.lane().pop_front(),
        Some(3)
    );
    drop(table);
    assert_eq!(retired.get(), 2);
}

#[test]
fn permit_columns() {
    type Slab = Exclusive<(), Epoch, (), 2>;
    fn short<C: Column>(column: C) {
        let slots = Slab::try_new(Count::new(2)).expect("two slots");
        assert!(matches!(
            Table::new(slots).try_pair(column),
            Err(Bounds {
                index: 2,
                capacity: 1
            })
        ));
    }
    short(pool::Lanes::<u8>::try_new(pool::Plan::new(2, 1).expect("one lane")).expect("pool"));
    short(Pending::<Cell<u32>, 2>::try_new(bounded::raw::U32::exact::<1>()).expect("pending"));
    let count = Count::new(2);
    region::Seed::scope(&mut (), |seed, ()| {
        let (region, install) = seed.split();
        let mut token = region.token();
        let one = Grants::<Epoch, u32>::try_new(1).expect("short");
        short(Some(Permits::new(token.bind(one))));

        let lanes = NonZero::<u32>::MIN.saturating_add(1);
        let accounts =
            credit::Accounts::<row::Ends>::try_new(lanes, [1, 1], [0, 0]).expect("two accounts");
        let states = States::try_states(accounts, [5, 7].into_iter())
            .expect("states")
            .try_slab::<u8, (), u8, _>(&token, 1, ())
            .expect("one node")
            .try_bind::<u8>(&token)
            .expect("book");
        assert!(states.get(2).is_none());
        let pool = recycle::Store::<u8>::try_new(Count::new(1)).expect("one item");
        let grants = Grants::<Epoch, u32, _>::try_new(2).expect("two permits");
        let gates = Some(Permits::new(token.bind(grants)));
        let pending = Pending::<(), 2>::try_new(bounded::raw::U32::exact::<2>()).expect("pending");
        let slots = Slab::try_new(count).expect("slab");
        let table = Table::new(slots)
            .try_pair(((), (pending, ((states, gates), ()))))
            .expect("columns");
        let (mut table, _, columns) = table.bind(install);
        let (mut states, gates) = columns.split();
        let gate = gates.some().expect("installed");
        let (vacant, row) = table.try_grant_in(1..2).expect("last").reserve();
        let key = row.split_shared().0.key();
        let old = vacant.key();
        let (cell, lane) = states.row(key).split();
        assert_eq!((*cell, lane.index()), (7, lanes));
        *cell = 9;
        vacant.stage(()).publish();
        table.try_occupied(old).expect("live").0.remove();
        let (vacant, row) = table.try_grant_in(1..2).expect("reuse").reserve();
        let key = row.split_shared().0.key();
        let epoch = vacant.key().generation();
        vacant.stage(()).publish();
        assert_eq!(states.lane(key).index(), lanes);
        assert_eq!(*states.get().get(1).expect("state").0, 9);
        gate.permit(key, &mut token)
            .claim(epoch)
            .continue_value()
            .expect("vacant")
            .arm(epoch);
        gate.get()
            .front(&mut token)
            .expect("waiting")
            .park(pool.take().expect("sole lease"));
        assert!(
            gate.permit(key, &mut token)
                .cancel(old.generation())
                .is_none()
        );
        drop(gate.permit(key, &mut token).cancel(epoch).expect("current"));
        assert!(pool.take().is_some());
    });
}
