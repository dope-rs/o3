pub mod common;

use std::cell::Cell;

use o3::{
    base::{
        cell::region,
        num::{Epoch, bounded::raw::U32},
    },
    depot::{
        arena::slab::{Vacancy, external::Exclusive, sibling},
        capacity::Count,
        queue::indexed::fifo,
    },
};

#[test]
fn selects_pending() {
    type Pending = sibling::Pending<Cell<u32>, 2>;
    type Slots = Exclusive<u8, Epoch, (), 2>;
    let count = U32::<1, 2>::exact::<2>();

    let pending = Pending::try_new(count).expect("pending");
    let queue = fifo::List::<(), U32<0, 2>>::try_count(count).expect("rearm");
    let peers = Box::<[u8]>::from([10, 11]);
    let slots = Slots::try_new(Count::new(2)).expect("slots");
    let table = sibling::Table::new(slots)
        .try_pair((queue, (pending, ((Some(peers), ()), ()))))
        .expect("matched");
    region::Seed::scope(&mut (), |seed, ()| {
        let (mut table, pending, others) = table.bind(seed);
        let mut peers = others.split().0.some().expect("peers");
        let [first, last] = [0, 1].map(|i| {
            let (vacant, row) = table.try_grant_in(i..i + 1).expect("grant").reserve();
            let key = row.split_shared().0.key();
            assert_eq!(key.position().get(), i + 1);
            vacant.stage(i as u8).publish();
            key
        });
        let (mut entry, _) = table.select(first).ok().expect("published");
        let tail = pending.entry(last);
        tail.state().set(7);
        pending.entry(first).push_if_idle::<0>();
        tail.push_if_idle::<0>();
        tail.clear::<0>();
        assert!(!tail.is_linked::<0>());
        tail.push_if_idle::<0>();
        pending.entry(first).push_if_idle::<0>();
        *entry.get_mut() = 2;
        assert_eq!(entry.remove(), 2);

        let (head, _) = pending.pop().expect("retired waiter");
        let table = table.select(head).err().expect("vacant");
        assert!(matches!(
            table.try_except(0..2, head.position().into_index::<1>().get()),
            Err(Vacancy::Full)
        ));
        let (key, state) = pending.pop().expect("live waiter");
        assert_eq!(state.get(), 7);
        let (entry, row) = table.select(key).ok().expect("still occupied");
        assert_eq!(*entry.get(), 1);
        drop(entry);
        assert_eq!(*peers.row(key).slot(), 11);
        let (mut accepted, _) = row.split_shared();
        assert_eq!(accepted.key().position().get(), 2);
        accepted.entry().schedule::<true>(());
        assert!(pending.is_empty());
        assert_eq!(*table.pop().expect("rearmed").get_mut(), 1);
    });
}
