pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, num::NonZero, ops::ControlFlow, ptr};

use common::{Counted, alloc::system::Tracker};
use o3::{
    alloc::tail,
    depot::{
        arena::linked::{
            chain, head,
            raw::{Cursor, Reserve},
        },
        capacity,
        raw::{Arena, Proof},
    },
    mem::credit,
};

#[test]
fn reuses_one_admission() {
    let drops = Cell::new(Some(0));
    let nodes = Arena::<Counted<_>>::try_new(1).expect("one node");
    let mut head = head::List::new();
    Tracker::assert_idle(|| {
        let mut reserve = nodes
            .try_reserve(capacity::Count::new(1))
            .expect("one admitted slot");
        for _ in 0..3 {
            // SAFETY: this reservation and empty list belong to the same node arena.
            unsafe {
                let mut cursor = Arena::cursor(Proof::same(&nodes, &mut head));
                Cursor::insert_from(
                    Proof::same(&mut cursor, Proof::available(&mut reserve)),
                    Counted(&drops),
                );
            }
            // SAFETY: the preceding insertion owns this exact list's only node.
            let (_, slot) = Arena::front_entry(unsafe { Proof::same(&nodes, &mut head) })
                .expect("inserted node")
                .take();
            // SAFETY: taking that node returns the same reservation's vacant slot.
            Reserve::recycle(unsafe { Proof::same(&mut reserve, slot) });
        }
    });
    assert_eq!(drops.get(), Some(3));
    assert_eq!(nodes.available(), 1);
}

#[test]
fn recycles_detached_slot() {
    let nodes = Arena::<i32>::try_new(1).expect("one node");
    let mut head = head::List::new();
    let mut slot = nodes.vacant().expect("initial vacancy");
    // SAFETY: head, slot, and every reinserted node belong to this arena.
    unsafe {
        for expected in [17, 23] {
            let mut cursor = Arena::cursor(Proof::same(&nodes, &mut head));
            Cursor::insert(Proof::same(&mut cursor, slot.insert(expected)));
            let value;
            (value, slot) = Arena::front_entry(Proof::same(&nodes, &mut head))
                .expect("inserted")
                .take();
            assert_eq!(value, expected);
            assert!(Arena::front_entry(Proof::same(&nodes, &mut head)).is_none());
            assert_eq!(nodes.available(), 0);
        }
        let mut reserve = nodes.try_reserve(capacity::Count::EMPTY).expect("empty");
        Reserve::recycle(Proof::same(&mut reserve, slot));
        assert_eq!(nodes.available(), 0);
        let claim = Reserve::claim(Proof::available(&mut reserve), 29);
        let mut cursor = Arena::cursor(Proof::same(&nodes, &mut head));
        Cursor::insert(Proof::same(&mut cursor, claim));
    }
    assert_eq!(nodes.available(), 0);
    assert_eq!(
        Arena::pop_front(unsafe { Proof::same(&nodes, &mut head) }),
        Some(29)
    );
    assert_eq!(nodes.available(), 1);
}

#[test]
fn shortage_keeps_capacity() {
    let nodes = Arena::<()>::try_new(1).expect("one node");
    let error = nodes
        .try_reserve(capacity::Count::new(2))
        .err()
        .expect("two simultaneous nodes");
    assert_eq!(
        error,
        credit::Error {
            requested: NonZero::<usize>::MIN.saturating_add(1),
            available: 1,
        }
    );
    assert_eq!(nodes.available(), 1);
}

#[test]
fn retains_links() {
    let owner = chain::List::new();
    let small = tail::Plan::try_new(2).expect("layout");
    let first = owner.push(
        small
            .try_allocate()
            .expect("first")
            .repeat(chain::Node::new(7), 7),
    );
    let header = first.header();
    let entries = first.as_slice();
    let mut old = owner.iter();
    let next = small.try_allocate().expect("second");
    owner.push(next.repeat(chain::Node::new(8), 8));
    assert!(ptr::eq(header, first.header()));
    assert!(ptr::eq(entries.as_ptr(), first.as_slice().as_ptr()));
    assert_eq!(entries, [7, 7]);
    assert_eq!(
        old.next().expect("retained iterator head").header().value,
        7
    );
    assert!(old.next().is_none());
}

#[test]
fn interleaves_insertions() {
    let owner = chain::List::new();
    let small = tail::Plan::try_new(2).expect("layout");
    let first = small.try_allocate().expect("first");
    let first = owner.push(first.repeat(chain::Node::new(7), 7));
    let mut fill = tail::Plan::try_new(3)
        .expect("layout")
        .try_allocate()
        .expect("prepared allocation")
        .fill(chain::Node::new(11));
    let block = loop {
        fill = match fill.next() {
            ControlFlow::Continue(vacant) => {
                let value = vacant.header().value + vacant.index();
                let memory = small.try_allocate().expect("inner allocation");
                owner.push(memory.repeat(chain::Node::new(value), value));
                assert_eq!(first.as_slice(), [7, 7]);
                vacant.insert(value)
            }
            ControlFlow::Break(block) => break block,
        };
    };
    let second = Tracker::assert_idle(|| owner.push(block));
    assert_eq!(second.as_slice(), [11, 12, 13]);
    assert_eq!(second.len(), 3);
    assert!(
        owner
            .iter()
            .map(|link| link.header().value)
            .eq([11, 13, 12, 11, 7])
    );
}

#[test]
fn frees_deep_chain() {
    let headers = Cell::new(Some(0));
    let items = Cell::new(Some(0));
    let (cold, freed) = {
        let build = Tracker::begin();
        let owner = chain::List::new();
        let plan = tail::Plan::try_new(1).expect("layout");
        for _ in 0..32_768 {
            let memory = plan.try_allocate().expect("chain allocation");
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
fn finishes_external() {
    let drops = Cell::new(Some(0));
    let nodes = Arena::<(Counted<&Cell<Option<usize>>>, u32)>::try_new(1).expect("one node");
    let mut vacant = unsafe { nodes.reserve() };
    vacant.get_mut().write((Counted(&drops), 0));
    let live = unsafe { vacant.assume_init() };
    drop(live);
    assert_eq!(drops.get(), Some(1));
    assert_eq!(nodes.available(), 1);
}
