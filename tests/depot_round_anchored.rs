pub mod common;

use std::{cell::Cell, num::NonZero, pin::pin, ptr};

use common::{alloc::system::Tracker, depot::arena::slab::external::Pinned};
use o3::depot::{
    arena::slab::{external::errors::Lookup, key::Generation, lookup},
    capacity::Count,
    queue::{links::Index, round::Anchored},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn rotates_anchors() {
    let drops = Cell::new(0);
    let ((), counts) = Tracker::counts(|| {
        let left = Index::try_new(0).expect("left");
        let right = Index::try_new(1).expect("right");
        let mut pool = pin!(
            Anchored::<_, Generation<4>, Cell<u8>>::try_new(
                Count::new(3),
                NonZero::new(2).expect("two owners")
            )
            .expect("allocation")
        );
        let rollback = pool
            .as_mut()
            .try_grant()
            .expect("vacancy")
            .lane(left)
            .expect("left");
        rollback.state().set(4);
        drop(rollback);
        let [(first, a), (second, b), (_, c)] = [left, right, left].map(|lane| {
            let slot = pool
                .as_mut()
                .try_grant()
                .expect("slot")
                .lane(lane)
                .expect("lane");
            let index = slot.index();
            let (key, mut entry) = slot.insert((Pinned::new(&drops), Cell::new(0)));
            let pin = entry.value();
            pin.0.address.set(ptr::from_ref(&pin.0));
            if index.raw() < 2 {
                entry.enqueue();
            } else {
                entry.park();
            }
            (key, index)
        });
        assert_eq!(first.generation().get(), 1);
        {
            let mut held = pool.as_mut().try_occupied(first).expect("current");
            held.value().1.set(1);
            let peek = held.select(None).expect("any");
            assert_eq!(peek.front().expect("same member").1.replace(2), 1);
            assert_eq!(peek.try_at(c).expect("peer").1.get(), 0);
        }

        let mut pick = pool.as_mut().select(None).expect("active").front();
        assert_eq!(pick.get().expect("selected").1.get(), 2);
        pick.try_append(c).expect("append").expect("peer").1.set(3);
        let mut popped = pick.into_member().ok().expect("retained front");
        assert_eq!(popped.value().1.get(), 2);
        popped.park();
        assert_eq!(
            pool.peek(None)
                .expect("any")
                .front()
                .expect("rotated")
                .1
                .get(),
            0
        );

        let turn = pool.as_mut().select(Some(left)).expect("exact");
        assert_eq!(turn.state().expect("owner").get(), 4);
        let mut pick = turn.front();
        assert!(pick.try_append(c).expect("duplicate").is_none());
        let mut popped = pick.into_member().ok().expect("last left");
        assert_eq!(popped.value().1.get(), 3);
        popped.discard();

        let mut pick = pool.as_mut().select(Some(left)).expect("left").front();
        assert!(pick.is_empty());
        assert!(pick.try_append(b).expect("other owner").is_some());
        let mut retry = pick.into_member().err().expect("retry");
        assert!(retry.try_append(a).expect("matching owner").is_none());
        retry.into_member().ok().expect("appended").discard();
        assert!(matches!(
            pool.as_mut()
                .select(None)
                .expect("any")
                .front()
                .try_append(a),
            Err(lookup::Error::Free { index: 0 })
        ));
        let slot = pool
            .as_mut()
            .try_grant()
            .expect("recycled")
            .lane(right)
            .expect("right");
        assert_eq!(slot.index(), a);
        let (_, mut reused) = slot.insert((Pinned::new(&drops), Cell::new(0)));
        let pin = reused.value();
        pin.0.address.set(ptr::from_ref(&pin.0));
        reused.park();
        assert!(matches!(
            pool.as_mut().try_occupied(first),
            Err(Lookup::Generation { .. })
        ));
        pool.as_mut().try_occupied(second).expect("right").discard();
        assert!(pool.owners().is_empty());
        assert_eq!(drops.get(), 3);
    });
    assert_eq!(drops.get(), 4);
    assert_eq!(counts, [2, 2]);
}
