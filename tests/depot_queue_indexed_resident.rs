pub mod common;

use std::{cell::Cell, mem, ptr};

use common::{Order, depot::queue::indexed::resident::Pairs};
use o3::{
    base::{Either, num::bounded::raw::NonZeroU32},
    depot::queue::indexed::fifo::resident::{Admission, Installed, Phase, Store, Ticket},
    mem::slot::{Left, Right},
};

#[test]
fn resident_ownership() {
    let order = Cell::new(Some(0));
    let store = Store::<Pairs>::try_new(NonZeroU32::<1, 1>::exact::<1>()).expect("one slot");
    let run = store.try_install().expect("first install");
    assert!(matches!(store.try_install::<()>(), Err(Installed)));
    assert!(matches!(store.try_reserve(), Err(Admission::Closed)));
    run.open();
    let mut ticket = Some(
        store
            .try_reserve()
            .expect("vacant")
            .insert::<Left<()>>(Order(&order, 1), None),
    );
    let slot = run.next().expect("queued");
    let selected = slot.start().expect("occupied");
    assert_eq!(selected.index::<0>().get(), 0);
    let Either::Left(first) = selected.split() else {
        unreachable!("first")
    };
    let mut loan = first.loan();
    let address = ptr::from_mut(loan.get_mut());
    loan.retry();
    let Either::Left(next) = Pairs::start(&run).split() else {
        unreachable!("next")
    };
    let mut loan = next.loan();
    assert!(ptr::eq(address, loan.get()));
    let retained = ptr::from_mut(loan.get_mut());
    slot.aux().set(Some(loan));
    assert!(Ticket::poll_slot::<true>(&mut ticket, Some(3)).is_none());
    let marked = run.next().expect("queued");
    assert_eq!(marked.phase(), Phase::Marked);
    assert!(marked.start().is_none());
    assert!(matches!(store.try_reserve(), Err(Admission::Full)));
    unsafe { (*retained).1 = 2 };
    let terminal = run
        .get(0)
        .expect("first slot")
        .aux()
        .take()
        .expect("parked loan");
    assert_eq!(terminal.complete(Order(&order, 3)), Some(Some(3)));
    assert!(slot.start().is_none());
    let values = Ticket::poll_slot::<false>(&mut ticket, None)
        .expect("published")
        .take();
    drop(ticket);
    let next = store
        .try_reserve()
        .expect("vacant")
        .insert::<Right<Left<()>>>(19, None);
    assert_eq!(order.get(), Some(0));
    drop(values);
    assert_eq!(order.get(), Some(23));

    for initial in [true, false] {
        let Either::Right(branch) = Pairs::start(&run).split() else {
            unreachable!("branch")
        };
        let Either::Left(pair) = branch.split() else {
            unreachable!("pair")
        };
        match (initial, pair.loan()) {
            (true, Either::Left(first)) => {
                let (input, second) = first.advance();
                second.insert(u64::from(input) + 1).retry();
            }
            (false, Either::Right(second)) => assert_eq!(second.complete(true), Some(None)),
            (true, _) => unreachable!("initial"),
            (false, _) => unreachable!("second"),
        }
    }
    assert!(matches!(
        next.poll::<false>(None).ok().expect("published").take(),
        Either::Right((20, true))
    ));

    let single = store
        .try_reserve()
        .expect("vacant")
        .insert::<Right<Right<()>>>(17, None);
    let Either::Right(branch) = Pairs::start(&run).split() else {
        unreachable!("branch")
    };
    let Either::Right(tail) = branch.split() else {
        unreachable!("tail")
    };
    let (count, finish) = tail.loan().advance();
    assert_eq!(finish.complete(count as u128), Some(None));
    assert!(matches!(
        single.poll::<false>(None).ok().expect("published").take(),
        Either::Right(17)
    ));

    for (input, detached) in [(4, true), (6, false)] {
        let ticket = store
            .try_reserve()
            .expect("vacant")
            .insert::<Left<()>>(Order(&order, input), None);
        let Either::Left(selected) = Pairs::start(&run).split() else {
            unreachable!("selected")
        };
        let expected = if detached {
            drop(ticket);
            None
        } else {
            mem::forget(ticket);
            Some(None)
        };
        assert_eq!(selected.loan().complete(Order(&order, input + 1)), expected);
        assert_eq!(order.get(), Some(2345));
        assert!(run.is_empty());
    }
    assert_eq!(run.pending(), 0);
    drop(run);
    drop(store);
    assert_eq!(order.get(), Some(234576));
}
