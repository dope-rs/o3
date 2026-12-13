pub mod common;

use std::{cell::Cell, mem};

use common::Counted;
use o3::depot::{
    arena::slab::key::Observation,
    capacity::Count,
    queue::indexed::keyed::{Entry, Order},
};

#[test]
fn retains_keyed_reply() {
    let drops = Cell::new(Some(0));
    let mut order = Order::<(u128, _), _>::try_new(Count::new(3)).expect("three slots");
    let (reserved, held) = order.at(2).expect("last slot").issue();
    mem::forget(held);
    let refusal = order.entry(reserved).err().expect("still reserved");
    assert!(matches!(refusal.error(), Observation::Reserved { .. }));

    let (stale, held) = order.at(1).expect("staging").issue();
    drop(held);
    let (key, issued) = order.in_range(1..2).expect("reused slot").issue();
    issued.push::<false>((11, Counted(&drops)));
    let refusal = order.entry(stale).err().expect("generation changed");
    assert!(matches!(refusal.error(), Observation::Generation { .. }));

    let front = order
        .at(0)
        .expect("control")
        .push::<true>((22, Counted(&drops)));
    assert!(front.is_front() && front.has_next());
    front.move_to_back();
    let Entry::Pending(member) = order.entry(key).expect("live") else {
        unreachable!("pending")
    };
    assert_eq!(member.get().0, 11);
    member.into_mut().0 += 1;
    assert_eq!(order.head().expect("rotated").0, key);
    let previous = order.front().expect("head").complete(Counted(&drops));
    assert_eq!(previous.0, 12);
    drop(previous);
    order.front().expect("control").discard();
    assert!(order.head().is_none() && !order.is_empty());
    assert!(order.at(key.index()).is_none());
    let Entry::Ready(reply) = order.entry(key).expect("retained key") else {
        unreachable!("ready")
    };
    let value = reply.remove();
    assert_eq!(drops.get(), Some(2));
    drop(value);
    assert!(order.is_empty());

    let fresh = order
        .at(key.index())
        .expect("returned slot")
        .push::<false>((33, Counted(&drops)));
    assert_ne!(fresh.key(), key);
    drop(fresh.complete(Counted(&drops)));
    drop(order);
    assert_eq!(drops.get(), Some(5));
}
