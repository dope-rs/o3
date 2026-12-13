pub mod common;

use std::{cell::UnsafeCell, mem::MaybeUninit, num::NonZero};

use common::buffer::provided::{Error, Native};
use o3::{
    base::cell::region,
    buffer::{
        self, View,
        hold::{
            limits::Bound,
            raw::{Retain, Staged},
        },
        pool::{Pool, state::Uninit},
        raw::Freeze as _,
        resident,
        storage::{
            Shared,
            provided::{
                native::raw::Ring,
                raw::{Arena, Paid},
            },
        },
        write::consume::Consume,
    },
    mem::slot::Vacant,
};

#[test]
fn staged_heads() -> Result<(), Error> {
    let pool = Pool::<Uninit>::try_new(1, 4).expect("pool");
    let mut arena = Arena::<(), _, Ring>::try_allocate(NonZero::<u16>::MIN.saturating_add(1))
        .map_err(Error::Allocation)?
        .initialize(Native([
            UnsafeCell::new(*b"wxyz"),
            UnsafeCell::new(*b"more"),
        ]));
    let mut domain = resident::Domain::new();
    let mut state = (&mut arena, &mut domain);
    let result = region::Seed::scope(&mut state, |seed, (arena, domain)| {
        let budget = domain.try_budget(8, seed).map_err(Error::Budget)?;
        let root = unsafe { arena.enter(2) };
        let pending = unsafe { root.select(0, 4) }.map_err(Error::NativeIndex)?;
        let loan = pending
            .publish()
            .map_err(|(_, error)| Error::Projection(error))?;
        let plain = loan.freeze();
        let mut span = pool.borrow().expect("stage");
        span.try_append(b"abcd").expect("prefix").commit();
        let mut cursor = Staged::try_new(span.freeze(), plain)
            .expect("admission")
            .bill::<Paid<()>>();
        assert!(cursor.try_consume(5).is_err());
        assert_eq!(cursor.total().get(), 8);
        let selected = cursor.select().expect("head");
        let left = selected.consume_max(1).continue_value().expect("partial");
        assert_eq!(left.source().as_ref(), b"bcd");
        assert_eq!(left.source().total().get(), 7);
        let range = View::new(left.source()).get(1..3).expect("range");
        let mut out = MaybeUninit::<Shared<resident::State<'_>>>::uninit();
        let vacant = Retain::try_share(range, budget, Bound::new(3), Vacant::new(&mut out))
            .expect("probe")
            .break_value()
            .expect("decline");
        let held = Retain::try_share(range, budget, Bound::new(4), vacant)
            .expect("share")
            .continue_value()
            .expect("admitted")
            .into_inner();
        assert_eq!(held.as_ref(), b"cd");
        assert_eq!(held.as_ref().as_ptr(), range.as_slice().as_ptr());
        let source = left.consume_max(3).break_value().expect("complete");
        let next = source.successor().expect("provided");
        assert_eq!(next.source().as_ref(), b"wxyz");
        assert_eq!(next.source().total().get(), 4);
        assert_eq!(pool.available(), 0);
        drop(held);
        assert_eq!(pool.available(), 1);
        buffer::raw::Input::from(next.into_inner())
            .try_prefix::<4>(1, NonZero::<usize>::MIN.saturating_add(1))
            .expect("offset")
            .commit();
        assert_eq!(cursor.as_ref(), b"yz");
        assert_eq!(cursor.total().get(), 2);
        let range = View::new(&cursor).get(1..2).expect("tail");
        let retained = Retain::try_retain(range, budget, Vacant::new(&mut out))
            .expect("hold")
            .into_inner();
        assert_eq!(retained.as_ref(), b"z");
        assert_eq!(retained.as_ref().as_ptr(), range.as_slice().as_ptr());
        assert_eq!(budget.resident(), 4);
        assert!(cursor.successor().is_none());
        drop(cursor);
        assert!(!root.has_returned());
        drop(retained);
        assert_eq!(budget.resident(), 0);
        assert_eq!(root.pop_returned().map(|pending| pending.bid()), Some(0));
        Ok(())
    });
    unsafe { arena.refund_ended() };
    result
}
