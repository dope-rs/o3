pub mod common;

use std::{alloc::Layout, array, mem};

use common::alloc::system::Tracker;
use o3::{
    alloc,
    base::cell::region::Seed,
    depot::arena::{flight, slab::Vacancy},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

type Store = flight::Store<u64, 24, 32>;
type Wire = flight::Wire<u64, 24, 32>;

#[test]
fn submit_flight_allocation() {
    Seed::scope(&mut Store::new(), |seed, store| {
        let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
        let drain = builder.drain();
        let start = Tracker::begin();
        let batch = builder.try_batch::<1, ()>([2]).expect("pair");
        let usage = start.finish();
        assert_eq!(usage.allocations, 2);
        assert_eq!(
            usage.allocated_bytes,
            14 * mem::size_of::<usize>() + mem::size_of::<Layout>()
        );
        let work = Tracker::begin();
        let [pair] = batch.groups();
        let first = pair.try_vacancy().expect("first");
        let second = pair.try_vacancy().expect("second");
        let stale = second.reserve(7, &port).wire();
        assert_eq!(Wire::from_exposed(stale.expose()), Some(stale));
        let held = first.reserve(11, &port);
        assert_ne!(stale, held.wire());
        assert!(port.bind(&drain, stale).is_none());
        let next = pair.try_vacancy().expect("rollback").reserve(13, &port);
        assert_ne!(next.wire(), stale);
        assert!(matches!(pair.try_vacancy(), Err(Vacancy::Full)));
        let bound = port.bind(&drain, held.wire()).expect("precommit");
        assert_eq!(bound.last(), 11);
        let ticket = held.commit();
        assert!(!ticket.is_pending());
        assert_eq!(ticket.value(), 11);
        assert!(port.bind(&drain, ticket.wire()).is_none());
        let wire = next.wire();
        let bound = port.bind(&drain, wire).expect("rollback");
        drop(next);
        assert!(matches!(pair.try_vacancy(), Err(Vacancy::Full)));
        assert_eq!(bound.last(), 13);
        assert!(port.bind(&drain, wire).is_none());
        drop(ticket);
        drop(pair);
        let [slots] = builder.try_batch::<1, ()>([1]).expect("reuse").groups();
        let held = slots.try_vacancy().expect("fresh");
        assert!(matches!(slots.try_vacancy(), Err(Vacancy::Full)));
        drop(held);
        work.finish().assert_idle();
    });
}

#[test]
fn submit_flight_batch() {
    Seed::scope(&mut Store::new(), |seed, store| {
        let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
        let start = Tracker::begin();
        let batch = builder.try_batch::<2, ()>([1, 2]).expect("two groups");
        assert_eq!(start.finish().allocations, 3);
        let work = Tracker::begin();
        drop(batch.groups());
        drop(builder.try_batch::<2, ()>([2, 1]).expect("reversed"));
        let [first] = builder.try_batch::<1, ()>([1]).expect("one").groups();
        let [second] = builder.try_batch::<1, ()>([2]).expect("two").groups();
        let left = first.try_vacancy().expect("left").reserve(29, &port);
        let right = second.try_vacancy().expect("right").reserve(31, &port);
        assert_ne!(left.wire(), right.wire());
        drop((left, right));
        drop((first, second));
        work.finish().assert_idle();
    });
}

#[test]
fn submit_flight_limits() {
    let max = (1 << 56) - 1;
    assert_eq!(Wire::from_exposed(max).expect("maximum").expose(), max);
    assert!(Wire::from_exposed(max + 1).is_none());
    Seed::scope(&mut flight::Store::<(), 3, 32>::new(), |seed, store| {
        let (mut builder, port) = store.begin::<_, (), ()>(seed.token());
        for count in 0..=4 {
            let [slots] = builder.try_batch::<1, ()>([count]).expect("fits").groups();
            let mut held = [const { None }; 4];
            for slot in &mut held[..count] {
                *slot = Some(slots.try_vacancy().expect("issued").reserve((), &port));
            }
            assert!(matches!(slots.try_vacancy(), Err(Vacancy::Full)));
        }
    });
}

#[test]
fn submit_flight_exhaustion() -> Result<(), Vacancy> {
    type Last = flight::Wire<u64, 32, 1>;
    Seed::scope(&mut flight::Store::<u64, 32, 1>::new(), |seed, store| {
        let (mut builder, port) = store.begin::<_, Last, ()>(seed.token());
        let drain = builder.drain();
        let [slots] = builder.try_batch::<1, ()>([3]).expect("three").groups();
        let first = slots.try_vacancy()?.reserve(1, &port);
        let second = slots.try_vacancy()?.reserve(2, &port).commit();
        let held = slots.try_vacancy()?;
        let wire = first.wire();
        let bound = port.bind(&drain, wire).expect("early");
        drop(first);
        let next = second.wire();
        drop(second);
        assert_eq!(port.bind(&drain, next).expect("detached").last(), 2);
        assert!(matches!(slots.try_vacancy(), Err(Vacancy::Full)));
        drop(held);
        let last = slots.try_vacancy()?.reserve(3, &port).commit();
        let end = last.wire();
        assert_eq!(port.bind(&drain, end).expect("attached").last(), 3);
        assert!(matches!(slots.try_vacancy(), Err(Vacancy::Full)));
        drop(last);
        assert!(matches!(slots.try_vacancy(), Err(Vacancy::Full)));
        assert_eq!(bound.value(), 1);
        drop(bound);
        assert!(matches!(slots.try_vacancy(), Err(Vacancy::NoIdentity)));
        drop(slots);
        let [empty] = builder.try_batch::<1, ()>([0]).expect("empty").groups();
        assert!(matches!(empty.try_vacancy(), Err(Vacancy::Full)));
        let [fresh] = builder.try_batch::<1, ()>([1]).expect("successor").groups();
        let new = fresh.try_vacancy()?.reserve(4, &port);
        for old in [wire, next, end] {
            assert_ne!(old, new.wire());
            assert!(port.bind(&drain, old).is_none());
        }
        Ok(())
    })
}

#[test]
fn submit_flight_directory() -> Result<(), Vacancy> {
    Seed::scope(&mut Store::new(), |seed, store| {
        let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
        let drain = builder.drain();
        let [first] = builder.try_batch::<1, ()>([1]).expect("one").groups();
        let ticket = first.try_vacancy()?.reserve(59, &port).commit();
        let wire = ticket.wire();
        for allowed in 0..3 {
            let start = Tracker::begin();
            let failed = Tracker::fail_after(allowed, || builder.try_batch::<2, ()>([2, 3]).err());
            assert_eq!(failed, Some(alloc::Error::Exhausted));
            let usage = start.finish();
            assert_eq!(usage.allocated_bytes, usage.deallocated_bytes);
            assert_eq!(port.bind(&drain, wire).expect("preserved").value(), 59);
        }
        drop(builder.try_batch::<2, ()>([2, 3]).expect("cancel growth"));
        let bound = port.bind(&drain, wire).expect("bound");
        let start = Tracker::begin();
        let batch = builder.try_batch::<2, ()>([2, 3]).expect("retry");
        assert_eq!(start.finish().allocations, 3);
        let work = Tracker::begin();
        let [left, right] = batch.groups();
        let a = left.try_vacancy()?.reserve(61, &port).commit();
        let b = right.try_vacancy()?.reserve(67, &port).commit();
        assert_eq!(a.wire().expose(), wire.expose() + 1);
        assert_ne!(b.wire(), wire);
        assert_ne!(b.wire(), a.wire());
        assert!(port.bind(&drain, wire).is_none());
        assert_eq!(bound.last(), ticket.value());
        drop(ticket);
        assert!(first.try_vacancy().is_ok());
        for active in [a, b] {
            assert_eq!(
                port.bind(&drain, active.wire()).expect("new").last(),
                active.value()
            );
        }
        assert_eq!(work.finish().allocations, 0);
        Ok::<_, Vacancy>(())
    })?;
    Seed::scope(&mut Store::new(), |seed, store| {
        let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
        let drain = builder.drain();
        let start = Tracker::begin();
        let groups: [_; 32] = array::from_fn(|_| {
            let [group] = builder.try_batch::<1, ()>([1]).expect("retain").groups();
            group
        });
        assert_eq!(start.finish().allocations, 32 + 4);
        for (value, group) in groups.iter().enumerate() {
            let ticket = group.try_vacancy()?.reserve(value as u64, &port).commit();
            assert_eq!(
                port.bind(&drain, ticket.wire()).expect("grown").last(),
                value as u64
            );
        }
        Ok(())
    })
}

#[test]
fn submit_flight_scopes() -> Result<(), Vacancy> {
    Seed::scope(&mut Store::new(), |seed, store| {
        let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
        let [first] = builder.try_batch::<1, ()>([1]).expect("first").groups();
        let ticket = first.try_vacancy()?.reserve(11, &port).commit();
        let wire = ticket.wire();
        Seed::scope(&mut Store::new(), |seed, other| {
            let (mut nested, port) = other.begin::<_, Wire, ()>(seed.token());
            let [group] = nested.try_batch::<1, ()>([1]).expect("second").groups();
            let next = group.try_vacancy()?.reserve(23, &port).commit();
            assert_eq!(next.wire(), wire);
            assert_eq!(port.bind(&nested.drain(), wire).expect("second").last(), 23);
            assert!(ticket.is_pending());
            Ok::<_, Vacancy>(())
        })?;
        drop(first);
        drop(ticket);
        let [other] = builder
            .try_batch::<1, ()>([1])
            .expect("independent")
            .groups();
        let next = other.try_vacancy()?.reserve(29, &port);
        assert_ne!(next.wire(), wire);
        assert_eq!(port.bind(&builder.drain(), wire).expect("first").last(), 11);
        let [reuse] = builder.try_batch::<1, ()>([1]).expect("reused").groups();
        let fresh = reuse.try_vacancy()?.reserve(31, &port);
        assert_eq!(fresh.wire().expose(), wire.expose() + (1 << 24));
        assert!(port.bind(&builder.drain(), wire).is_none());
        Ok(())
    })
}
