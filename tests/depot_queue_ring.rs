pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, collections::VecDeque};

use common::{
    Order,
    alloc::system::Tracker,
    depot::{model::Lcg, queue::ring::PushBack as _},
};
use o3::depot::{capacity::Count, queue::ring};

#[test]
fn reserves_pop_vacancy() {
    let mut queue =
        (ring::Fifo::try_new(Count::new(2))).expect("the two-slot FIFO ring must allocate");
    assert_eq!(queue.push_back(1), Ok(()));
    assert_eq!(queue.push_back(2), Ok(()));

    let mut front = (queue.front_entry()).expect("an occupied ring has a front entry");
    *front.get_mut() = 3;
    let (value, vacant) = front.take();
    assert_eq!(value, 3);
    vacant.push_front(value);

    assert_eq!(queue.pop_front(), Some(3));
    assert_eq!(queue.pop_front(), Some(2));
    assert!(queue.front_entry().is_none());
}

#[test]
fn mutates_wrapped_ranges() {
    let mut empty = ring::Fifo::<u8>::try_new(Count::EMPTY).expect("empty queue storage");
    empty.clear();
    assert_eq!((&mut empty).into_iter().next(), None);
    assert_eq!(empty.as_slices(), (&[][..], &[][..]));
    let mut queue = ring::Fifo::try_new(Count::new(3)).expect("wrapped queue storage");
    for value in 0..3 {
        assert_eq!(queue.push_back(value), Ok(()));
    }
    assert_eq!(queue.pop_front(), Some(0));
    assert_eq!(queue.push_back(3), Ok(()));
    assert_eq!(queue.as_slices(), (&[1, 2][..], &[3][..]));
    {
        let mut values = (&mut queue).into_iter();
        *values.next().expect("wrapped front remains initialized") = 4;
        *values.nth(1).expect("wrapped back remains initialized") = 5;
    }
    for value in &mut queue {
        *value *= 2;
    }
    assert_eq!(queue.pop_front(), Some(8));
    assert_eq!(queue.pop_front(), Some(4));
    assert_eq!(queue.pop_front(), Some(10));
    assert_eq!((&mut queue).into_iter().next(), None);
    assert_eq!(queue.as_slices(), (&[][..], &[][..]));
    for len in [3_usize, 1, 3] {
        queue.clear();
        for value in 0..len {
            assert_eq!(queue.push_back(value), Ok(()));
        }
        assert!((&queue).into_iter().copied().eq(0..len));
    }
}

#[test]
fn stops_wrapped_scan() {
    let order = Cell::new(Some(0));
    let mut queue = ring::Fifo::try_new(Count::new(6)).expect("ring capacity");
    for value in 1..=8 {
        queue.push_back(Order(&order, value)).expect("vacancy");
        if value <= 3 {
            drop(queue.pop_front());
        }
    }
    Tracker::assert_idle(|| {
        let mut scan = ring::raw::Scan::new(&mut queue);
        scan.front().expect("fourth").keep();
        scan.front().expect("fifth").discard();
        let mut sixth = scan.front().expect("sixth");
        sixth.get_mut().1 = 9;
        sixth.keep();
        scan.front().expect("seventh").discard();
    });
    assert_eq!(order.get(), Some(12357));
    assert!((&queue).into_iter().map(|entry| entry.1).eq([8, 4, 9]));
    drop(queue);
    assert_eq!(order.get(), Some(12357849));
}

#[test]
fn handles_zst_capacity() {
    let mut queue = (ring::Fifo::<()>::try_new(Count::MAX))
        .expect("the maximum-capacity ZST ring must be allocation-free");
    assert!(queue.vacant().map(|vacant| vacant.push_front(())).is_some());
    assert_eq!(queue.push_back(()), Ok(()));
    assert_eq!(queue.len(), 2);
    assert_eq!((&mut queue).into_iter().count(), 2);
    assert_eq!(queue.pop_front(), Some(()));
    assert_eq!(queue.pop_front(), Some(()));
}

#[test]
fn matches_ring_model() {
    let mut fixed = (ring::Fifo::<u32>::try_new(Count::new(17)))
        .expect("the seventeen-slot ring model must allocate");
    let mut model = VecDeque::with_capacity(17);
    let mut rng = Lcg::<1>::new(1u64);
    for _ in 0..10_000 {
        let state = rng.advance();
        match (state >> 61) % 3 {
            0 => {
                let value = state as u32;
                let actual = fixed.push_back(value);
                let want = if model.len() == 17 {
                    Err(value)
                } else {
                    model.push_back(value);
                    Ok(())
                };
                assert_eq!(actual, want);
            }
            1 => {
                let value = state as u32;
                let actual = fixed
                    .try_vacant()
                    .map(|vacant| vacant.push_front(value))
                    .map_err(|full| full.capacity());
                let want = if model.len() == 17 {
                    Err(17)
                } else {
                    model.push_front(value);
                    Ok(())
                };
                assert_eq!(actual, want);
            }
            _ => assert_eq!(fixed.pop_front(), model.pop_front()),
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
    fixed
        .try_vacant()
        .expect("drained queue has a vacancy")
        .push_back(6);
    assert_eq!(fixed.pop_front(), Some(6));
}

#[test]
fn drops_wrapped_prefix() {
    for clear in [false, true] {
        let order = Cell::new(Some(0));
        {
            let mut queue = ring::Fifo::try_new(Count::new(4)).expect("wrapped drop ring");
            for value in 1..=4 {
                queue
                    .push_back(Order(&order, value))
                    .expect("available slot");
            }
            for _ in 0..3 {
                assert!(queue.pop_front().is_some());
            }
            assert_eq!(order.get(), Some(123));
            for value in 5..=6 {
                queue
                    .push_back(Order(&order, value))
                    .expect("available slot");
            }
            assert_eq!(order.get(), Some(123));
            if clear {
                queue.clear();
                assert!(queue.is_empty());
                assert_eq!(order.get(), Some(123456));
                queue
                    .vacant()
                    .expect("cleared slot")
                    .push_front(Order(&order, 7));
            }
        }
        assert_eq!(order.get(), Some(if clear { 1234567 } else { 123456 }));
    }
}

#[test]
fn rejects_reservation() {
    let pool = Tracker::assert_idle(|| ring::Pool::<u8>::try_new(Count::EMPTY));
    let pool = pool.expect("empty allocation");
    let error = pool.try_reserve();
    assert!(
        error.is_err_and(|error| error.capacity() == 0),
        "empty domain"
    );
    assert!(pool.take_front().is_none());
    let rejected = Tracker::fail_after(0, || ring::Pool::<u64>::try_new(Count::new(4)));
    assert!(matches!(rejected, Err(o3::alloc::Error::Exhausted)));
}

#[test]
fn retains_capacity() {
    let pool = ring::Pool::try_new(Count::new(2)).expect("two slots");
    let first = pool.try_reserve().expect("first reservation");
    let second = pool.try_reserve().expect("second reservation");
    let error = pool.try_reserve();
    assert!(
        error.is_err_and(|error| error.capacity() == 2),
        "leased capacity is unavailable"
    );
    assert!(pool.is_empty());
    second.push_back(2);
    first.push_back(1);
    let (value, lease) = pool.take_front().expect("first publication");
    assert_eq!(value, 2);
    assert_eq!(pool.len(), 1);
    assert!(pool.try_reserve().is_err());
    lease.push_back(value);
    for expected in [1, 2] {
        let (value, lease) = pool.take_front().expect("publication order");
        assert_eq!(value, expected);
        lease.release();
    }
    let first = pool.try_reserve().expect("released first slot");
    let second = pool.try_reserve().expect("released second slot");
    first.release();
    second.release();
}

#[test]
fn rotates_reservations() {
    for capacity in [2, 3, 63, 64, 65] {
        let (pool, usage) = Tracker::usage(|| ring::Pool::try_new(Count::new(capacity)));
        assert_eq!(usage, (1, capacity as usize * size_of::<u64>()));
        let pool = pool.expect("exact allocation");
        let mut model = VecDeque::from_iter(0..u64::from(capacity));
        for value in model.iter().copied() {
            pool.try_reserve()
                .expect("initial capacity")
                .push_back(value);
        }
        let (retained, lease) = pool.take_front().expect("retained front");
        assert_eq!(Some(retained), model.pop_front());
        Tracker::assert_idle(|| {
            for _ in 0..4096 {
                let (value, slot) = pool.take_front().expect("queued front");
                assert_eq!(Some(value), model.pop_front());
                assert!(pool.try_reserve().is_err());
                slot.push_back(value);
                model.push_back(value);
            }
            lease.push_back(retained);
            model.push_back(retained);
            assert_eq!(pool.len(), capacity as usize);
            assert!(pool.try_reserve().is_err());
        });
        while let Some((value, lease)) = pool.take_front() {
            assert_eq!(Some(value), model.pop_front());
            lease.release();
        }
        assert!(model.is_empty());
    }
}

#[test]
fn releases_reservations() {
    let pool = ring::Pool::<()>::try_new(Count::new(1)).expect("zero-sized slot");
    for _ in 0..4096 {
        let lease = pool.try_reserve().expect("available reservation");
        lease.release();
    }
    let lease = pool.try_reserve().expect("retained reservation");
    assert!(pool.try_reserve().is_err());
    assert!(pool.is_empty());
    lease.release();
    pool.try_reserve().expect("released capacity").release();
}

#[test]
fn drops_queued_values_once() {
    let released = {
        let (value, released) = {
            let pool = ring::Pool::try_new(Count::new(4)).expect("owner");
            for value in 0..4 {
                pool.try_reserve()
                    .expect("reserved slot")
                    .push_back(Box::new(value));
            }
            let (value, lease) = pool.take_front().expect("detached value");
            lease.release();
            pool.try_reserve()
                .expect("released slot")
                .push_back(Box::new(4));
            (value, Tracker::begin())
        };
        assert_eq!(released.finish().deallocations, 5);
        assert_eq!(*value, 0);
        Tracker::begin()
    };
    assert_eq!(released.finish().deallocations, 1);
}
