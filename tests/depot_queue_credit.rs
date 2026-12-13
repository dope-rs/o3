pub mod common;

use std::{cell::Cell, num::NonZero, task::Poll};

use common::Order;
use o3::{
    base::cell::region,
    depot::{
        arena::linked::row::{self, Reservation as _},
        queue::pool::fair::credit::{Accounts, Admission, Book, Shortage, WaitList},
    },
    mem::credit::fair::{Axis, Cause},
};

#[test]
fn fair_egress_activation() {
    region::Seed::scope(&mut (), |seed, ()| {
        let mut token = seed.token();
        let count = NonZero::new(2).expect("two lanes");
        let accounts = Accounts::try_new(count, [1, 8], [1, 0]).expect("accounts");
        let slab = row::Slab::<(), (), (), _, _>::try_new(&token, 2, accounts, ())
            .expect("slots")
            .try_bind::<u8>(&token)
            .expect("wait list");
        let queue = slab.book();
        let [a, b] = [0, 1].map(|i| slab.lane(i).expect("lane"));
        let large = row::Charge::<1>::try_new(7).expect("pair");
        assert!(a.account().fits([2, 8]) && !b.account().fits([2, 8]));
        let body = a.try_one(&mut token, 6).expect("initial");
        let [_, axis] = Axis::ALL;
        assert_eq!(
            b.try_draft(&mut token, [1, 3]).err(),
            Some(Admission::Credit(Cause::Exhausted {
                axis,
                required: 3,
                available: 2
            }))
        );
        assert_eq!(queue.shared(&token), [1, 2]);
        assert!(
            a.poll_pair(region::Cells::from_token(&mut token), large, 2)
                .is_pending()
        );
        assert_eq!(a.try_draft(&mut token, [1, 1]).err(), Some(Admission::Busy));
        assert_eq!(
            b.try_draft(&mut token, [1, 1]).err(),
            Some(Admission::Queued { demand: [1, 1] })
        );
        assert!(
            b.poll_one(region::Cells::from_token(&mut token), 2, 3)
                .is_pending()
        );
        assert_eq!(queue.pick(&mut token).expect("bypass").key(), 3);
        let stale = queue.pick(&mut token).expect("abandoned pick");
        assert_eq!(stale.commit(Err(3)), Err(3));
        assert_eq!(queue.shared(&token), [1, 2]);
        assert!(
            b.poll_one(region::Cells::from_token(&mut token), 2, 4)
                .is_pending()
        );
        assert!(queue.pick(&mut token).is_none());
        assert!(!queue.is_pending());
        body.rollback(&mut token);
        assert!(queue.is_pending());
        let oldest = queue.pick(&mut token).expect("refreshed demand");
        assert_eq!(oldest.key(), 2);
        oldest.commit(Ok::<_, ()>(())).expect("activation");
        assert_eq!(queue.shared(&token), [0, 0]);
        assert!(queue.pick(&mut token).is_none());
        let Poll::Ready(Ok(pair)) = a.poll_pair(region::Cells::from_token(&mut token), large, 2)
        else {
            panic!("grant");
        };
        pair.rollback(&mut token);
        assert_eq!(queue.shared(&token), [1, 8]);
        let next = queue.pick(&mut token).expect("next");
        assert_eq!(next.key(), 4);
        next.commit(Ok::<_, ()>(())).expect("activation");
        assert!(!queue.is_pending());
        assert_eq!(queue.shared(&token), [0, 6]);
        b.account().cancel(&mut token);
        assert_eq!(queue.shared(&token), [1, 8]);
        assert!(queue.pick(&mut token).is_none());
    });
}

#[test]
fn fair_egress_ticket_order() {
    region::Seed::scope(&mut (), |seed, ()| {
        let mut token = seed.token();
        let count = NonZero::new(7).expect("seven lanes");
        let accounts = Accounts::try_new(count, [1, 8], [0, 0]).expect("accounts");
        let slab = row::Slab::<(), (), (), _, _>::try_new(&token, 1, accounts, ())
            .expect("slot")
            .try_bind::<u8>(&token)
            .expect("wait list");
        let queue = slab.book();
        let lanes = [0, 1, 2, 3, 4, 5, 6].map(|i| slab.lane(i).expect("lane"));
        let posted = lanes[0].try_one(&mut token, 8).expect("initial");
        let cells = region::Cells::from_token(&mut token);
        for (lane, key) in lanes.into_iter().zip(1..=7) {
            assert!(lane.poll_one(cells, u32::from(key), key).is_pending());
        }
        lanes[3].account().cancel(&mut token);
        let cells = region::Cells::from_token(&mut token);
        for key in [8, 9] {
            assert!(lanes[0].poll_one(cells, 8, key).is_pending());
        }
        posted.rollback(&mut token);
        for key in [9, 2, 3, 5, 6, 7] {
            let selected = queue.pick(&mut token).expect("ticket");
            assert_eq!(selected.key(), key);
            assert_eq!(selected.commit(Err(key)), Err(key));
        }
        assert!(!queue.is_pending());
        assert_eq!(queue.shared(&token), [1, 8]);
    });
}

#[test]
fn fair_egress_draft() {
    let mut order = Cell::new(Some(0));
    region::Seed::scope(&mut order, |seed, order| {
        let mut token = seed.token();
        let count = NonZero::new(2).expect("two lanes");
        let accounts = Accounts::try_new(count, [3, 10], [0, 0]).expect("accounts");
        let slab = row::Slab::<Order<'_>, (), (), _, _>::try_new(&token, 2, accounts, ())
            .expect("slots")
            .try_bind::<u8>(&token)
            .expect("wait list");
        let [a, b] = [0, 1].map(|i| slab.lane(i).expect("lane"));
        let mut draft = a.try_draft(&mut token, [3, 10]).expect("draft");
        assert_eq!(
            draft.try_entry(11).err(),
            Some(Shortage::Resident {
                requested: 11,
                available: 10
            })
        );
        assert_eq!(draft.remaining(), [3, 10]);
        for (id, size) in [(1, 4), (2, 3)] {
            draft
                .try_entry(size)
                .expect("entry")
                .insert(Order(order, id), (), ());
        }
        assert_eq!(
            draft.try_entry(3).err(),
            Some(Shortage::Storage { available: 0 })
        );
        assert_eq!(draft.publish(), Err([1, 3]));
        assert_eq!(order.get(), Some(12));
        assert_eq!(slab.book().shared(&token), [3, 10]);
        let mut retry = b.try_draft(&mut token, [1, 3]).expect("retry");
        retry
            .try_entry(3)
            .expect("reclaimed")
            .insert(Order(order, 3), (), ());
        assert_eq!(retry.try_entry(1).err(), Some(Shortage::Entries));
        retry.publish().expect("complete");
        assert_eq!(slab.book().shared(&token), [2, 7]);
        drop(b.acks(&mut token).head().expect("head").pop());
        assert_eq!(order.get(), Some(123));
        assert_eq!(slab.book().shared(&token), [3, 10]);
    });
}

#[test]
fn linked_credit() {
    region::Seed::scope(&mut (), |seed, ()| {
        let mut token = seed.token();
        let count = NonZero::new(2).expect("two lanes");
        let accounts = Accounts::<()>::try_new(count, [1, 8], [1, 3]).expect("accounts");
        assert!(accounts.lane(2).is_none());
        let first = accounts.lane(0).expect("first");
        assert_eq!(first.index().get(), 1);
        assert!(first.can_charge([2, 10]));
        assert!(!first.fits([2, 11]));
        let queue = WaitList::<u8, _>::try_bind(&token, accounts).expect("wait list");
        let second = queue.lane(1).expect("second");
        assert_eq!(second.index(), count);
        assert!(!second.can_charge([2, 9]));
        assert!(second.fits([1, 9]));
        second.cancel(&mut token);
        assert!(queue.pick(&mut token).is_none());
        assert_eq!(queue.shared(&token), [1, 8]);
    });
}
