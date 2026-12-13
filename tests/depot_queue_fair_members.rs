pub mod common;

use common::Order;
use o3::{
    base::cell::region,
    depot::queue::pool::{self, fair},
};
use std::{cell::Cell, num::NonZero, ptr};

#[test]
fn shares_member_tail() {
    const ONE: NonZero<u32> = NonZero::<u32>::MIN;
    const TWO: NonZero<u32> = ONE.saturating_add(1);
    const MAX: NonZero<u32> = NonZero::<u32>::MAX;

    region::Seed::scope(&mut (), |seed, ()| {
        let mut token = seed.token();
        let trace = Cell::new(Some(0));
        let plan = pool::Plan::fair(3, 2).expect("one shared slot");
        let table = fair::Table::<_, Cell<Option<Order<'_>>>>::try_new(plan, &token)
            .expect("member allocation");
        let [a, b] = [0, 1].map(|i| table.get(i).expect("member"));
        assert!(table.get(2).is_none());
        a.state().set(Some(Order(&trace, 6)));
        b.state().set(Some(Order(&trace, 7)));
        for tag in [1, 2] {
            a.try_push(&mut token, Order(&trace, tag), ONE, TWO, TWO)
                .expect("slot");
        }
        let mut item = Order(&trace, 3);
        for (weight, count, expected) in [
            (MAX, TWO, fair::PushError::Count(3)),
            (MAX, MAX, fair::PushError::Weight(u64::from(MAX.get()) + 2)),
            (ONE, MAX, fair::PushError::Full),
        ] {
            let result = a.try_push(&mut token, item, weight, count, MAX);
            let (returned, error) = result.err().expect("full");
            assert_eq!(error, expected);
            item = returned;
        }
        b.try_push(&mut token, item, ONE, TWO, TWO)
            .expect("other reservation");

        for lane in [&a, &b, &a] {
            lane.enqueue::<false>();
        }
        for lane in [&a, &b] {
            lane.enqueue::<true>();
        }
        for lane in [&a, &b] {
            let state = table.take_front::<false>().expect("notification");
            assert!(ptr::eq(state, lane.state()));
        }
        assert!(table.take_front::<false>().is_none());
        let (member, empty) = table.drain_one::<true>(&mut token).expect("partial drain");
        assert!(!empty && member.is_linked::<true>());
        assert_eq!(trace.get(), Some(1));
        b.try_push(&mut token, Order(&trace, 4), ONE, TWO, TWO)
            .expect("refunded slot");
        let (member, empty) = table.drain_one::<true>(&mut token).expect("complete drain");
        assert!(empty && !member.is_linked::<true>());
        let (member, empty) = table.drain_one::<true>(&mut token).expect("next member");
        assert!(!empty && ptr::eq(member.state(), b.state()));
        assert_eq!(trace.get(), Some(123));

        table.start_scan();
        for (lane, empty) in [(a, true), (b, false)] {
            let (member, scan) = table.current().expect("scan");
            assert_eq!(member.is_empty(), empty);
            assert!(ptr::eq(member.state(), lane.state()));
            scan.advance();
        }
        assert!(table.current().is_none() && table.is_pending());
        drop(table);
        assert_eq!(trace.get(), Some(123674));
    });
}
