pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, collections::VecDeque};

use common::{
    Order,
    alloc::system::Tracker,
    depot::{model::Lcg, queue::ring::Fill as _},
};
use o3::depot::{capacity::Count, queue::ring};

#[test]
fn mutates_wrapped_ranges() {
    let mut empty = ring::Fifo::try_new(Count::EMPTY).expect("empty");
    empty.clear();
    let mut queue = ring::Fifo::try_new(Count::new(3)).expect("queue");
    queue.fill(0..3);
    assert_eq!(queue.pop_front(), Some(0));
    queue.fill([3]);
    assert_eq!(queue.as_slices(), (&[1, 2][..], &[3][..]));
    let mut values = (&mut queue).into_iter();
    *values.next().expect("front") = 4;
    *values.nth(1).expect("back") = 5;
    for value in &mut queue {
        *value *= 2;
    }
    for expected in [8, 4, 10] {
        assert_eq!(queue.pop_front(), Some(expected));
    }
    for drained in [&mut empty, &mut queue] {
        assert_eq!(drained.as_slices(), (&[][..], &[][..]));
        assert_eq!(drained.into_iter().next(), None);
    }
    for len in [3, 1, 3] {
        queue.clear();
        queue.fill(0..len);
        assert!((&queue).into_iter().copied().eq(0..len));
    }
}

#[test]
fn stops_wrapped_scan() {
    let order = Cell::new(Some(0));
    let mut queue = ring::Fifo::try_new(Count::new(6)).expect("ring capacity");
    for value in 1..=8 {
        queue.fill([Order(&order, value)]);
        if value <= 3 {
            drop(queue.pop_front());
        }
    }
    Tracker::assert_idle(|| {
        let mut scan = ring::raw::Scan::new(&mut queue);
        scan.front().expect("fourth").keep();
        let fifth = scan.front().expect("fifth").detach().into_inner();
        assert_eq!(fifth.1, 5);
        drop(fifth);
        let mut sixth = scan.front().expect("sixth");
        sixth.get_mut().1 = 9;
        sixth.keep();
        drop(scan.front().expect("seventh").detach());
    });
    assert_eq!(order.get(), Some(12357));
    assert!((&queue).into_iter().map(|entry| entry.1).eq([8, 4, 9]));
    drop(queue);
    assert_eq!(order.get(), Some(12357849));
}

#[test]
fn matches_ring_model() {
    let mut fixed = ring::Fifo::try_new(Count::new(17)).expect("queue");
    let mut model = VecDeque::with_capacity(fixed.capacity());
    let mut rng = Lcg::<1>::new(1u64);
    for _ in 0..10_000 {
        let state = rng.advance();
        let value = state as u32;
        match ((state >> 61) % 3, model.len() == 17) {
            (2, _) => assert_eq!(fixed.pop_front(), model.pop_front()),
            (0, true) => assert!(fixed.vacant().is_none()),
            (_, true) => assert!(fixed.try_vacant().is_err_and(|full| full.capacity() == 17)),
            (0, false) => {
                fixed.fill([value]);
                model.push_back(value);
            }
            (_, false) => {
                fixed.try_vacant().expect("spare slot").push_front(value);
                model.push_front(value);
            }
        }
        assert_eq!(fixed.len(), model.len());
        assert!((&fixed).into_iter().eq(model.iter()));
        assert_eq!(fixed.front(), model.front());
        assert_eq!(fixed.is_empty(), model.is_empty());
        assert_eq!(fixed.is_full(), model.len() == 17);
    }
    for expected in model {
        assert_eq!(fixed.pop_front(), Some(expected));
    }
    assert_eq!(fixed.pop_front(), None);
    fixed.fill([6]);
    assert_eq!(fixed.pop_front(), Some(6));
}

#[test]
fn drops_wrapped_prefix() {
    for clear in [false, true] {
        let order = Cell::new(Some(0));
        let mut queue = ring::Fifo::try_new(Count::new(4)).expect("wrapped drop ring");
        queue.fill((1..=4).map(|v| Order(&order, v)));
        for _ in 0..3 {
            assert!(queue.pop_front().is_some());
        }
        assert_eq!(order.get(), Some(123));
        queue.fill((5..=6).map(|v| Order(&order, v)));
        assert_eq!(order.get(), Some(123));
        if clear {
            queue.clear();
            assert!(queue.is_empty());
            assert_eq!(order.get(), Some(123456));
            queue.vacant().expect("slot").push_front(Order(&order, 7));
        }
        drop(queue);
        assert_eq!(order.get(), Some(if clear { 1234567 } else { 123456 }));
    }
}

#[test]
fn rejects_reservation() {
    let pool = Tracker::assert_idle(|| ring::Pool::<u8>::try_new(Count::EMPTY));
    let pool = pool.expect("empty allocation");
    assert!(pool.try_reserve().is_err_and(|error| error.capacity() == 0));
    assert!(pool.take_front().is_none());
    let rejected = Tracker::fail_after(0, || ring::Pool::<u64>::try_new(Count::new(4)));
    assert!(matches!(rejected, Err(o3::alloc::Error::Exhausted)));
}

#[test]
fn rotates_reservations() {
    for capacity in [2, 3, 63, 64, 65] {
        let (pool, usage) = Tracker::usage(|| ring::Pool::try_new(Count::new(capacity)));
        assert_eq!(usage, (1, capacity as usize * size_of::<u64>()));
        let pool = pool.expect("exact allocation");
        let first = pool.try_reserve().expect("first");
        let second = pool.try_reserve().expect("second");
        if capacity == 2 {
            assert!(pool.try_reserve().is_err_and(|full| full.capacity() == 2));
            assert!(pool.is_empty());
        }
        second.push_back(0);
        first.push_back(1);
        for value in 2..u64::from(capacity) {
            pool.try_reserve().expect("space").push_back(value);
        }
        let (retained, lease) = pool.take_front().expect("retained front");
        assert_eq!(retained, 0);
        let queued = capacity as usize - 1;
        assert_eq!(pool.len(), queued);
        assert!(pool.try_reserve().is_err());
        let mut order = (1..u64::from(capacity)).cycle();
        Tracker::assert_idle(|| {
            for expected in order.by_ref().take(4096) {
                let (value, slot) = pool.take_front().expect("queued front");
                assert_eq!(value, expected);
                assert!(pool.try_reserve().is_err());
                slot.push_back(value);
            }
            lease.push_back(retained);
            assert_eq!(pool.len(), capacity as usize);
            assert!(pool.try_reserve().is_err());
        });
        for expected in order.take(queued).chain([0]) {
            let (value, _) = pool.take_front().expect("requeued");
            assert_eq!(value, expected);
        }
        assert!(pool.take_front().is_none());
        let first = pool.try_reserve().expect("first refund");
        let second = pool.try_reserve().expect("second refund");
        drop((first, second));
    }
}

#[test]
fn releases_reservations() {
    let pool = ring::Pool::<()>::try_new(Count::new(1)).expect("zero-sized slot");
    for _ in 0..4096 {
        drop(pool.try_reserve().expect("refunded"));
    }
    let lease = pool.try_reserve().expect("retained reservation");
    assert!(pool.try_reserve().is_err());
    assert!(pool.is_empty());
    drop(lease);
    drop(pool.try_reserve().expect("released capacity"));
}

#[test]
fn drops_queued_values_once() {
    let pool = ring::Pool::try_new(Count::new(4)).expect("owner");
    for value in 0..4 {
        pool.try_reserve()
            .expect("space")
            .push_back(Box::new(value));
    }
    let (value, lease) = pool.take_front().expect("detached value");
    drop(lease);
    pool.try_reserve().expect("refund").push_back(Box::new(4));
    let released = Tracker::begin();
    drop(pool);
    released.assert_freed(5, 4 * (size_of::<Box<i32>>() + size_of::<i32>()));
    assert_eq!(*value, 0);
    let released = Tracker::begin();
    drop(value);
    released.assert_freed(1, size_of::<i32>());
}

#[test]
fn reserves_chain() {
    use o3::depot::{capacity::Limit, queue::ring::raw::Batch};

    let mut queue = ring::Fifo::try_new(Count::new(3)).expect("queue");
    queue.fill([1, 2]);
    let two = Limit::<2>::fixed::<2>();
    assert!(matches!(Batch::try_new(&mut queue, two), Err(full) if full.capacity() == 3));
    assert_eq!(queue.pop_front(), Some(1));
    let mut batch = Batch::try_new(&mut queue, two).expect("two spots");
    assert!(batch.vacant().is_some());
    batch.vacant().expect("last").push_back(3);
    assert!(batch.vacant().is_none());
    Batch::try_new(&mut queue, Limit::<2>::fixed::<1>())
        .expect("spare")
        .vacant()
        .expect("wrap")
        .push_back(4);
    assert!((&queue).into_iter().copied().eq([2, 3, 4]));
}
