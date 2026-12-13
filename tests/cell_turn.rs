pub mod common;

use std::{
    cell::Cell,
    future::{pending, poll_fn},
    pin::pin,
    task::{Poll, Waker},
};

use common::{
    Counted,
    turn::{Input, Tick, Transfer, Watch},
};
use o3::base::cell::turn::{Machine, Pair};

#[test]
fn lends_each_turn() {
    let mut machine = pin!(Pair::<Input>::adapt(async |mut access| {
        assert_eq!(access.step(Tick), Some(true));
        let mut inner = 0;
        let child = pin!(Pair::<Input>::adapt(async |mut child| child.step(Tick)));
        assert_eq!(child.poll(&mut &mut inner), Poll::Ready(Some(true)));
        assert_eq!(inner, 1);
        assert_eq!(access.step(Tick), Some(false));

        let mut saved = None;
        let waker = poll_fn(|cx| match saved.take() {
            Some(waker) => Poll::Ready(waker),
            None => {
                saved = Some(cx.waker().clone());
                Poll::Pending
            }
        })
        .await;
        assert_eq!(waker.data(), Waker::noop().data());
        waker.wake();
        access.step(Tick)
    }));
    let (mut first, mut second) = (0, 0);
    assert!(machine.as_mut().poll(&mut &mut first).is_pending());
    assert_eq!(machine.poll(&mut &mut second), Poll::Ready(Some(true)));
    assert_eq!((first, second), (2, 1));
}

#[test]
fn retires_access() {
    let drops = Cell::new(Some(0));
    let maker = Counted(&drops);
    drop(Pair::<Input>::adapt(async move |_| maker));
    assert_eq!(drops.get(), Some(1));

    let inactive = Cell::new(false);
    {
        let machine = pin!(Pair::<Input>::adapt(async |access| {
            let _body = Counted(&drops);
            let _watch = Watch(access, &inactive);
            pending::<()>().await
        }));
        assert!(machine.poll(&mut &mut 0).is_pending());
    }
    assert!(inactive.get());
    assert_eq!(drops.get(), Some(2));

    let mut ready = pin!(Pair::<Input>::adapt(async |_| {
        let _body = Counted(&drops);
    }));
    assert!(ready.as_mut().poll(&mut &mut 0).is_ready());
    assert_eq!(drops.get(), Some(3));
    assert!(ready.poll(&mut &mut 0).is_pending());
}

#[test]
fn publishes_for_drop() {
    let mut pair = Pair::<Input>::new();
    let (mut access, mut driver) = pair.split();
    let mut other = Pair::<Input>::new();
    let (held, mut nested) = other.split();
    let inactive = Cell::new(true);
    let value = Watch(held, &inactive);
    let (mut outer, mut inner) = (0, 0);
    assert_eq!(access.step(Tick), None);
    let result = driver.poll(
        &mut &mut outer,
        pin!(async {
            let dropped = nested.poll(&mut &mut inner, pin!(async move { drop(value) }));
            assert!(dropped.is_ready());
            access.step(Tick)
        }),
    );
    assert_eq!(result, Poll::Ready(Some(true)));
    assert_eq!(access.step(Tick), None);
    assert_eq!((outer, inner, inactive.get()), (1, 1, false));
}

#[test]
fn keeps_inner_loan() {
    let mut machine = pin!(Pair::<Transfer>::adapt(async |mut access| {
        let mut next = Poll::Pending;
        poll_fn(|_| {
            assert_eq!(access.step(Transfer), Some(()));
            std::mem::replace(&mut next, Poll::Ready(()))
        })
        .await
    }));
    let first = 1;
    let mut left = (&first, Cell::new(&0));
    assert!(machine.as_mut().poll(&mut left).is_pending());
    {
        let second = 2;
        let mut right = (&second, Cell::new(&0));
        assert!(machine.poll(&mut right).is_ready());
        assert!(std::ptr::eq(right.1.get(), &second));
    }
    assert!(std::ptr::eq(left.1.get(), &first));
}
