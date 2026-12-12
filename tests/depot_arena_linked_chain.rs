pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, num::NonZero, ops::ControlFlow, ptr};

use common::{Counted, alloc::system::Tracker, depot::arena::linked::Tag};
use o3::{
    alloc::tail,
    depot::{
        self,
        arena::linked::{self, chain, fifo, head},
        capacity,
    },
};

#[test]
fn reuses_one_admission() {
    let drops = Cell::new(Some(0));
    let nodes = depot::raw::Arena::<Counted<_>>::try_new(1).expect("one node");
    let mut head = head::List::new();
    Tracker::assert_idle(|| {
        let mut reserve = nodes
            .try_reserve(capacity::Count::new(1))
            .expect("one admitted slot");
        for _ in 0..3 {
            // SAFETY: this reservation and empty list belong to the same node arena.
            unsafe {
                let mut cursor = nodes.cursor(&mut head);
                let claim = linked::raw::Reserve::claim(
                    depot::raw::Proof::new(&mut reserve),
                    Counted(&drops),
                );
                linked::raw::Cursor::insert(depot::raw::Proof::new((&mut cursor, claim)));
            }
            // SAFETY: the preceding insertion owns this exact list's only node.
            let (_, slot) = unsafe { nodes.front_entry(&mut head) }
                .expect("inserted node")
                .take();
            // SAFETY: taking that node returns the same reservation's vacant slot.
            linked::raw::Reserve::recycle(unsafe { depot::raw::Proof::new((&mut reserve, slot)) });
        }
    });
    assert_eq!(drops.get(), Some(3));
    assert_eq!(nodes.available(), 1);
}

#[test]
fn recycles_detached_slot() {
    let nodes = depot::raw::Arena::<i32>::try_new(1).expect("one node");
    let mut head = head::List::new();
    let slot = (nodes.vacant()).expect("initial vacancy");
    // SAFETY: the slot and cursor belong to this arena and list.
    unsafe {
        let mut cursor = nodes.cursor(&mut head);
        linked::raw::Cursor::insert(depot::raw::Proof::new((&mut cursor, slot.insert(17))));
    }
    // SAFETY: the preceding insertion owns this exact list's only node.
    let (value, slot) = unsafe { nodes.front_entry(&mut head) }
        .expect("initial node")
        .take();
    assert_eq!(value, 17);
    assert!(unsafe { nodes.front_entry(&mut head) }.is_none());
    assert_eq!(nodes.available(), 0);
    // SAFETY: take retains the detached slot and its original arena.
    unsafe {
        let mut cursor = nodes.cursor(&mut head);
        linked::raw::Cursor::insert(depot::raw::Proof::new((&mut cursor, slot.insert(23))));
    }
    {
        let mut reserve = nodes
            .try_reserve(capacity::Count::EMPTY)
            .expect("no additional slot");
        // SAFETY: reinsertion put the detached slot back on the same list.
        let (value, slot) = unsafe { nodes.front_entry(&mut head) }
            .expect("reinserted node")
            .take();
        assert_eq!(value, 23);
        // SAFETY: both the reservation and detached slot belong to this arena.
        unsafe {
            linked::raw::Reserve::recycle(depot::raw::Proof::new((&mut reserve, slot)));
            let claim = linked::raw::Reserve::claim(depot::raw::Proof::new(&mut reserve), 29);
            let mut cursor = nodes.cursor(&mut head);
            linked::raw::Cursor::insert(depot::raw::Proof::new((&mut cursor, claim)));
        }
    }
    assert_eq!(nodes.available(), 0);
    assert_eq!(unsafe { nodes.pop_front(&mut head) }, Some(29));
    assert_eq!(nodes.available(), 1);
}

#[test]
fn shortage_keeps_capacity() {
    let nodes = depot::raw::Arena::<()>::try_new(1).expect("one node");
    let error = nodes
        .try_reserve(capacity::Count::new(2))
        .err()
        .expect("two simultaneous nodes");
    assert_eq!(
        error,
        capacity::Shortage {
            requested: NonZero::<usize>::MIN.saturating_add(1),
            available: 1,
        }
    );
    assert_eq!(nodes.available(), 1);
}

#[test]
fn retains_links() {
    let owner = chain::List::new();
    let memory = tail::Plan::try_new(2)
        .expect("layout")
        .try_allocate()
        .expect("first allocation");
    let first = owner.push(memory.repeat(chain::Node::new(7), 7));
    let header = first.header();
    let entries = first.as_slice();
    let mut old = owner.iter();
    let mut fill = tail::Plan::try_new(3)
        .expect("layout")
        .try_allocate()
        .expect("prepared allocation")
        .fill(chain::Node::new(11));
    let block = loop {
        fill = match fill.next() {
            ControlFlow::Continue(vacant) => {
                let value = vacant.header().value + vacant.index();
                vacant.insert(value)
            }
            ControlFlow::Break(block) => break block,
        };
    };
    let second = Tracker::assert_idle(|| owner.push(block));
    assert_eq!(second.as_slice(), [11, 12, 13]);
    assert_eq!(second.len(), 3);
    assert!(ptr::eq(header, first.header()));
    assert!(ptr::eq(entries.as_ptr(), first.as_slice().as_ptr()));
    assert_eq!(entries, [7, 7]);
    assert_eq!(
        old.next().expect("retained iterator head").header().value,
        7
    );
    assert!(old.next().is_none());
    assert!(owner.iter().map(|link| link.header().value).eq([11, 7]));
}

#[test]
fn interleaves_insertions() {
    let owner = chain::List::new();
    let memory = tail::Plan::try_new(1)
        .expect("layout")
        .try_allocate()
        .expect("initial allocation");
    let first = owner.push(memory.repeat(chain::Node::new(3), 3));
    let memory = tail::Plan::try_new(2)
        .expect("layout")
        .try_allocate()
        .expect("outer allocation");
    let mut fill = memory.fill(chain::Node::new(7));
    let block = loop {
        fill = match fill.next() {
            ControlFlow::Continue(vacant) => {
                let value = vacant.header().value;
                let memory = tail::Plan::try_new(1)
                    .expect("layout")
                    .try_allocate()
                    .expect("inner allocation");
                owner.push(memory.repeat(chain::Node::new(value + 1), value + 1));
                assert_eq!(first.as_slice(), [3]);
                vacant.insert(value)
            }
            ControlFlow::Break(block) => break block,
        };
    };
    let outer = owner.push(block);
    assert_eq!(outer.as_slice(), [7, 7]);
    assert!(
        owner
            .iter()
            .map(|link| link.header().value)
            .eq([7, 8, 8, 3])
    );
}

#[test]
fn frees_deep_chain() {
    let headers = Cell::new(Some(0));
    let items = Cell::new(Some(0));
    let (cold, freed) = {
        let build = Tracker::begin();
        let owner = chain::List::new();
        for _index in 0..32_768 {
            let memory = tail::Plan::try_new(1)
                .expect("layout")
                .try_allocate()
                .expect("chain allocation");
            let mut fill = memory.fill(chain::Node::new(Counted(&headers)));
            let block = loop {
                fill = match fill.next() {
                    ControlFlow::Continue(vacant) => vacant.insert(Counted(&items)),
                    ControlFlow::Break(block) => break block,
                };
            };
            owner.push(block);
        }
        let cold = build.finish();
        assert_eq!(cold.allocations, 32_768);
        (cold, Tracker::begin())
    };
    freed.assert_freed(cold.allocations, cold.allocated_bytes);
    assert_eq!((headers.get(), items.get()), (Some(32_768), Some(32_768)));
}

#[test]
fn carries_claim_identity() {
    let mut pool = depot::raw::Arena::<_, Tag>::try_new(1).expect("one-slot linked permit pool");
    let mut queue = fifo::Fifo::new();

    {
        let claimed = pool.permit().map(|permit| permit.claim(5));
        assert!(claimed.is_some(), "the new pool must expose its one permit");
    }
    assert_eq!(pool.available(), 1);

    let claim = pool.permit().expect("vacant slot").claim(7);
    // SAFETY: this claim and the empty FIFO belong to this exact pool.
    linked::raw::Live::push_back(unsafe { depot::raw::Proof::new((claim, &mut queue)) });
    assert_eq!(pool.available(), 0);
    assert!(pool.permit().is_none());
    *unsafe { pool.back_mut(queue.back().expect("live tail")) } = 11;
    assert_eq!(unsafe { pool.queue(&mut queue) }.pop_front(), Some(11));

    let claim = pool.permit().expect("recycled slot").claim(13);
    // SAFETY: popping returned the FIFO's only slot to this same pool.
    linked::raw::Live::push_back(unsafe { depot::raw::Proof::new((claim, &mut queue)) });
    let mut front = unsafe { pool.queue(&mut queue) }
        .front_entry()
        .expect("live head");
    assert_eq!(*front.get_mut(), 13);
    front.discard();
    assert!(queue.is_empty());
    assert_eq!(pool.available(), 1);
}
