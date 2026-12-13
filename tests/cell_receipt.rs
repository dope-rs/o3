use std::{cell::Cell, mem, ptr, task::Poll};

use o3::{
    base::cell::raw::Phase,
    depot::{
        capacity::Count,
        queue::indexed::slab::{Conflict, Paired},
    },
};

pub mod common;

use common::Counted;

#[test]
fn settles_once() {
    let contexts = Cell::new(Some(0));
    let outcomes = Cell::new(Some(0));
    let source = Paired::<(), (), (), _, u8, _>::try_new(Count::new(1)).expect("one slot");
    let first = source
        .try_reserve()
        .expect("first")
        .publish((), Counted(&contexts), None);
    let (old, ()) = source.take().expect("first plan");
    assert!(first.cancel().is_none());
    assert_eq!(contexts.get(), Some(1));

    let reserved = source.try_reserve().expect("second");
    let result = source.try_settle(old, Counted(&outcomes));
    let (conflict, outcome) = result.err().expect("reserved");
    assert_eq!(conflict, Conflict::Phase(Phase::Reserved));
    drop(reserved);
    let (conflict, outcome) = source.try_settle(old, outcome).err().expect("vacant");
    assert_eq!(conflict, Conflict::Phase(Phase::Vacant));

    let mut pending = source
        .try_reserve()
        .expect("reuse")
        .publish((), Counted(&contexts), Some(1));
    let (key, ()) = source.take().expect("next plan");
    assert!(pending.poll(2).is_pending());
    let (conflict, outcome) = source.try_settle(old, outcome).err().expect("stale");
    assert_eq!(conflict, Conflict::Phase(Phase::Pending(key.generation())));
    let (context, wake) = source.try_settle(key, outcome).expect("matching epoch");
    assert_eq!(wake, Some(2));
    assert_eq!(contexts.get(), Some(1));
    drop(context);
    let result = source.try_settle(key, Counted(&contexts));
    let (conflict, rejected) = result.err().expect("duplicate");
    assert_eq!(conflict, Conflict::Phase(Phase::Settled(key.generation())));
    assert!(ptr::eq(rejected.0, &contexts));
    drop(rejected);
    let Poll::Ready((outcome, ticket)) = pending.poll(3) else {
        panic!("missing outcome")
    };
    assert!(ptr::eq(outcome.0, &outcomes));
    assert_eq!(outcomes.get(), Some(0));
    drop((outcome, ticket));
    assert!(pending.poll(4).is_pending());
    drop(pending);

    for cancel in [true, false] {
        let owner = source
            .try_reserve()
            .expect("vacant")
            .publish((), Counted(&contexts), None);
        let (key, ()) = source.take().expect("plan");
        let result = source.try_settle(key, Counted(&outcomes));
        drop(result.expect("settled"));
        if cancel {
            let saved = owner.cancel().expect("settled outcome");
            assert_eq!(outcomes.get(), Some(1));
            drop(saved);
        } else {
            mem::forget(owner);
        }
    }
    assert_eq!(outcomes.get(), Some(2));
    drop(source);
    assert_eq!(outcomes.get(), Some(3));
    assert_eq!(contexts.get(), Some(5));
}
