use std::{cell::Cell, num::NonZero, ptr};

use o3::{
    base::cell::region::Seed,
    depot::arena::linked::{Binding, Grants, Group},
};

#[test]
fn grant_handoff() {
    let slots = Grants::<Cell<u8>, _>::try_new(NonZero::new(2).expect("pair"), 7).expect("slots");
    Seed::scope(&mut (&slots, 3), |seed, pair| {
        let live = Binding::new(pair, seed);
        let owner = live.grants();
        assert_eq!((*live.context(), *owner.header()), (3, 7));
        let mut batch = Group::default();
        let first = owner.take().expect("first");
        let watch = owner.get(&first);
        watch.set(1);
        owner.push_back(&mut batch, first);
        let held = owner.take().expect("reserved");
        owner.put(held);
        let last = owner.take().expect("cancelled");
        owner.get(&last).set(2);
        owner.push_back(&mut batch, last);
        assert!(owner.take().is_none());

        let mut drain = owner.drain(batch);
        let (row, grant) = drain.next().expect("front");
        assert!(ptr::eq(row, watch));
        owner.put(grant);
        let again = owner.take().expect("returned");
        let mut next = Group::default();
        owner.get(&again).set(3);
        owner.push_back(&mut next, again);
        let (row, grant) = drain.next().expect("successor");
        assert_eq!((row.get(), watch.get()), (2, 3));
        assert!(drain.next().is_none());
        owner.put(grant);
        let (row, grant) = owner.drain(next).next().expect("reused");
        assert!(ptr::eq(row, watch));
        owner.put(grant);
    });
}
