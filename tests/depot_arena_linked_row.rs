pub mod common;

use std::{
    cell::Cell,
    mem,
    num::NonZero,
    ptr,
    task::{Poll, ready},
};

use common::Order;
use o3::{
    base::{Either, cell::region},
    depot::{
        arena::linked::row::{self, Reservation as _},
        queue::pool::fair::credit,
    },
};

#[test]
fn row_lifecycle() {
    let mut drops = [const { Cell::new(Some(0)) }; 3];
    region::Seed::scope(&mut drops, |seed, [order, queued, detached]| {
        let mut token = seed.token();
        let wire = NonZero::<u32>::MIN;
        let accounts = credit::Accounts::<row::Ends>::try_new(NonZero::<u32>::MIN, [3, 9], [0, 0])
            .expect("one lane");
        let slab = row::Slab::<Order<'_>, (), NonZero<u32>, _, _>::try_new(&token, 3, accounts, ())
            .expect("three rows");
        assert!(slab.lane(1).is_none());
        let lane = slab.lane(0).expect("installed lane");
        lane.try_one(&mut token, 4)
            .expect("head")
            .commit(&mut token, Order(order, 3), (), wire);

        let mut draft = lane.try_draft(&mut token, [2, 5]).expect("draft");
        assert!(draft.try_entry(2).is_ok());
        draft
            .try_entry(2)
            .expect("first")
            .insert(Order(order, 1), (), wire);
        assert_eq!(
            draft.try_entry(4).err(),
            Some(credit::Shortage::Resident {
                requested: 4,
                available: 3,
            })
        );
        draft
            .try_entry(1)
            .expect("second")
            .insert(Order(order, 2), (), wire);
        assert_eq!(draft.publish(), Err([0, 2]));
        assert_eq!(order.get(), Some(12));

        let mut retry = lane.try_draft(&mut token, [2, 5]).expect("refunded");
        for (resident, id) in [(2, 4), (3, 5)] {
            retry
                .try_entry(resident)
                .expect("reserved")
                .insert(Order(order, id), (), wire);
        }
        retry.publish().expect("complete");
        let head = lane.take_front(&mut token).expect("published");
        assert_eq!(head.get().1, 3);
        head.restore();
        let restored = lane.take_front(&mut token).expect("restored");
        drop(restored.into_inner());
        drop(lane.take_front(&mut token).expect("first appended"));
        assert_eq!(order.get(), Some(1234));
        let tail = lane.take_front(&mut token).expect("second appended");
        assert_eq!(tail.get().1, 5);
        mem::forget(tail);
        assert!(lane.take_front(&mut token).is_none());

        for (id, resident) in [(6, 2), (7, 4)] {
            lane.try_one(&mut token, resident)
                .expect("recycled")
                .commit(&mut token, Order(queued, id), (), wire);
        }
        let first = lane.front(&mut token).expect("queued");
        assert_eq!(first.discard().expect("successor").geometry(), (wire, 4));
        let mut pending = lane.try_draft(&mut token, [1, 2]).expect("last space");
        pending
            .try_entry(2)
            .expect("remaining row")
            .insert(Order(detached, 8), (), wire);
        mem::forget(pending);
        assert_eq!(
            lane.try_one(&mut token, 1).err(),
            Some(row::Admission::Storage)
        );
    });
    assert_eq!(drops.map(Cell::into_inner), [Some(1234), Some(67), Some(8)]);
}

#[test]
fn staged_settlement() {
    let mut order = Cell::new(Some(0));
    let settled = region::Seed::scope(&mut order, |seed, order| {
        let mut token = seed.token();
        let accounts = credit::Accounts::<row::Ends>::try_new(NonZero::<u32>::MIN, [3, 7], [0, 0])
            .expect("one lane");
        type Value<'a> = row::Item<Order<'a>, Order<'a>, NonZero<u8>>;
        let slab = row::Slab::<Value<'_>, mem::MaybeUninit<()>, NonZero<u32>, _, _>::try_new(
            &token,
            2,
            accounts,
            (),
        )
        .expect("pair")
        .try_bind::<u8>(&token)
        .expect("wait list");
        let lane = slab.lane(0).expect("installed lane");
        let charge = row::Charge::<2>::try_new(3).expect("bound");
        assert!(row::Charge::<2>::try_new(u32::MAX as usize).is_none());
        let wire = NonZero::<u32>::MIN;
        let cells = region::Cells::from_token(&mut token);
        let first = ready!(lane.poll_one(cells, 2, 7)).expect("one");
        let refused = ready!(lane.poll_pair(cells, charge, 7));
        assert_eq!(refused.err(), Some(row::Failure::Storage(1)));
        assert_eq!(slab.book().shared(&token), [2, 5]);
        let posted = first.post(
            &mut token,
            Value::header(Order(order, 1)),
            mem::MaybeUninit::new(()),
            wire,
        );
        drop(posted.cancel());
        assert!(lane.is_empty());
        assert_eq!(slab.book().shared(&token), [3, 7]);

        let cleared = ready!(lane.poll_pair(region::Cells::from_token(&mut token), charge, 7))
            .expect("admission")
            .stage_body(Order(order, 2))
            .clear();
        assert_eq!(order.get(), Some(12));
        assert_eq!(slab.book().shared(&token), [1, 2]);
        cleared.rollback(&mut token);

        let pair = ready!(lane.poll_pair(region::Cells::from_token(&mut token), charge, 7))
            .expect("restored");
        let Err(staged) = pair.stage_body(Order(order, 3)).try_admit(4) else {
            unreachable!("excess")
        };
        let rejected = staged.reject(&mut token);
        assert_eq!(order.get(), Some(12));
        drop(rejected);
        assert_eq!(slab.book().shared(&token), [3, 7]);

        let staged = ready!(lane.poll_pair(region::Cells::from_token(&mut token), charge, 7))
            .expect("refund")
            .stage_body(Order(order, 5));
        let address = ptr::from_ref(staged.get());
        let Ok(admitted) = staged.try_admit(1) else {
            unreachable!("admit")
        };
        let (prefix, body) = admitted.split();
        let tag = NonZero::<u8>::MIN;
        let full = wire.saturating_add(1);
        prefix.commit(
            &mut token,
            Value::header(Order(order, 4)),
            mem::MaybeUninit::new(()),
            full,
        );
        body.commit(&mut token, wire, tag);
        assert_eq!(slab.book().shared(&token), [1, 4]);

        let mut partial = lane.acks(&mut token);
        partial.head().expect("prefix").shrink(wire);
        let (_, initial, left, next) = lane.cursor(&token).expect("prefix").split();
        assert_eq!((initial, left), (full, wire));
        let (item, _, _, end) = next.expect("body").split();
        assert_eq!(ptr::from_ref(item.source()), address);
        assert!(end.is_none());

        let mut heads = lane.acks(&mut token);
        let head = heads.head().expect("prefix");
        assert_eq!(head.left(), wire);
        assert!(matches!(
            Value::split(head.pop().split().0),
            Either::Left(_)
        ));
        let tail = heads.head().expect("body").pop().split().0;
        assert_eq!(ptr::from_ref(tail.source()), address);
        let Either::Right((body, saved)) = Value::split(tail) else {
            unreachable!("body")
        };
        assert_eq!(saved, tag);
        drop(body);
        assert!(heads.head().is_none());
        assert_eq!(slab.book().shared(&token), [3, 7]);
        Poll::Ready(())
    });
    assert!(settled.is_ready());
    assert_eq!(order.get(), Some(12345));
}
