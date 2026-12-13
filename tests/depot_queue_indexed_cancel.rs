pub mod common;

use std::{cell::Cell, task::Poll};

use common::Counted;
use o3::base::num::{Epoch, bounded};
use o3::depot::{
    map::{self, keyed::exact::Refusal},
    queue::indexed::lanes::entry,
};

#[test]
fn offer_keeps_generation() {
    let drops = Cell::new(Some(0));
    let epoch = Epoch::INITIAL.checked_add(1 << 48).expect("high epoch");
    let first = entry::raw::Stamp(bounded::raw::U32::<0, 1>::exact::<0>(), epoch);
    let next = entry::raw::Stamp(first.0, epoch.checked_add(1).expect("second generation"));
    let rows = entry::raw::Registry::try_new(map::Plan::fixed::<1>()).expect("registry");
    rows.enqueue(first, Counted(&drops), 1).expect("first row");
    let offer = rows.offer().expect("first offer");
    assert_eq!(offer.key(), first);
    assert!(rows.abandon(first).is_none());
    assert_eq!(rows.poll(first, 2), None);
    assert_eq!(rows.complete(first, 4), None);
    let denied = rows.enqueue(next, Counted(&drops), 3);
    let refusal = denied.err().expect("reserved generation");
    assert_eq!(
        refusal.discard(),
        Refusal::Held {
            key: next,
            stored: first
        }
    );
    assert_eq!(drops.get(), Some(1));
    let payload = offer.submit();
    assert_eq!(rows.cancel(), Some(first));
    assert_eq!(rows.cancel(), None);
    rows.settle(first, None);
    rows.enqueue(next, Counted(&drops), 3)
        .expect("recycled row");
    let offer = rows.offer().expect("second offer");
    assert_eq!(rows.complete(first, 7), None);
    assert!(rows.abandon(next).is_none());
    drop(offer);
    assert_eq!(drops.get(), Some(2));
    assert_eq!(rows.pending(), (false, false, false));
    drop(payload);
    assert_eq!(drops.get(), Some(3));
}

#[test]
fn defer_preserves_order() {
    let first = entry::raw::Stamp(bounded::raw::U32::<0, 1>::exact::<0>(), Epoch::INITIAL);
    let second = entry::raw::Stamp(bounded::raw::U32::<0, 1>::exact::<1>(), Epoch::INITIAL);
    let rows = entry::raw::Registry::try_new(map::Plan::fixed::<2>()).expect("registry");
    rows.enqueue(first, 31, 1).expect("queued first");
    rows.enqueue(second, 32, 2).expect("queued second");
    drop(rows.offer().expect("busy first"));
    assert_eq!(rows.pending(), (true, true, false));
    assert!(rows.retry().is_continue());
    assert!(rows.retry().is_break());
    let offer = rows.offer().expect("ready before promoted");
    assert_eq!(offer.key(), second);
    assert_eq!(rows.poll(second, 3), Some(Poll::Pending));
    assert_eq!(offer.submit(), 32);
    assert_eq!(rows.complete(second, 42), Some(3));
    assert_eq!(rows.poll(second, 4), Some(Poll::Ready(42)));
    assert_eq!(rows.poll(second, 4), None);
    let offer = rows.offer().expect("deferred");
    assert_eq!(offer.reject(10), (31, Some(1)));
    assert_eq!(rows.poll(first, 5), Some(Poll::Ready(10)));
    rows.enqueue(first, 51, 6).expect("first again");
    rows.enqueue(second, 52, 7).expect("second again");
    drop(rows.offer().expect("defer first again"));
    assert_eq!(rows.reject(12), Some((52, 7)));
    assert_eq!(rows.reject(13), Some((51, 6)));
    assert_eq!(rows.reject(14), None);
}
