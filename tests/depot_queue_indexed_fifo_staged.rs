pub mod common;

use std::{cell::Cell, mem::MaybeUninit};

use common::Counted;
use o3::{
    alloc,
    depot::{
        capacity::Count,
        raw::{StagedNode, StagedPhase},
    },
};

#[test]
fn drops_live_once() {
    let queued = Cell::new(Some(0));
    let parked = Cell::new(Some(0));
    let mut storage = StagedNode::init(alloc::array::Block::try_new(Count::new(1), ()).unwrap());
    let node: &mut StagedNode<u64, Counted<_>, Counted<_>> = &mut storage[0];
    assert!(matches!(node.phase.get(), StagedPhase::Vacant));
    unsafe {
        node.key_ptr().write(7);
        node.queued_ptr().write(Counted(&queued));
    }
    node.phase.set(StagedPhase::Queued);
    let address = node.parked_ptr();

    let old = unsafe { node.replace_parked(Counted(&parked)) };
    assert!(matches!(node.phase.get(), StagedPhase::Parked));
    assert_eq!(unsafe { *node.key_ptr() }, 7);
    assert_eq!(node.parked_ptr(), address);
    assert_eq!((queued.get(), parked.get()), (Some(0), Some(0)));
    drop(old);
    let old = unsafe { node.replace_queued(Counted(&queued)) };
    assert!(matches!(node.phase.get(), StagedPhase::Queued));
    assert_eq!((queued.get(), parked.get()), (Some(1), Some(0)));
    drop(old);

    std::mem::forget(unsafe { node.replace_parked(Counted(&parked)) });
    assert!(matches!(node.phase.get(), StagedPhase::Parked));
    unsafe { node.drop_parked() };
    assert_eq!((queued.get(), parked.get()), (Some(1), Some(2)));
}

#[test]
fn keeps_copy_value_across_phase_change() {
    let mut storage = MaybeUninit::uninit();
    let node = StagedNode::<u64, u64, u64>::write(&mut storage, 0);
    unsafe {
        node.key_ptr().write(9);
        node.queued_ptr().write(13);
    }
    node.phase.set(StagedPhase::Queued);
    let retained = unsafe { node.queued_ptr().read() };
    unsafe { node.set_parked(17) };
    assert!(matches!(node.phase.get(), StagedPhase::Parked));
    assert_eq!(unsafe { *node.parked_ptr() }, 17);
    assert_eq!(unsafe { node.replace_queued(retained) }, 17);
    assert!(matches!(node.phase.get(), StagedPhase::Queued));
    assert_eq!(unsafe { *node.queued_ptr() }, retained);
    assert_eq!(unsafe { *node.key_ptr() }, 9);
}
