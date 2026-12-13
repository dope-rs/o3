pub mod common;

use std::{cell::Cell, mem, ptr};

use common::{
    Counted, Owner,
    alloc::{AlignedZst, system::Tracker},
    depot::arena::{Grants, Receipt},
};
use o3::{
    alloc,
    base::cell::region::Seed,
    depot::arena::{flight, slab::Vacancy},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

type Store = flight::Store<u8, 3, 2>;
type Wire = flight::Wire<u8, 3, 2>;

#[test]
fn submit_flight_wire() {
    for bits in [0, 7, 32] {
        assert!(Wire::from_exposed(bits).is_none());
    }
    assert!(flight::Wire::<(), 0, 1>::from_exposed(1).is_none());
    assert_eq!(
        flight::Wire::<(), 32, 32>::from_exposed(u64::MAX)
            .expect("full width")
            .expose(),
        u64::MAX
    );
    let mut invalid = flight::Store::<(), 1, 33>::new();
    Seed::scope(&mut invalid, |seed, store| {
        let (mut builder, _) = store.begin::<_, (), ()>(seed.token());
        assert_eq!(
            builder.try_batch::<1, ()>([1]).err(),
            Some(alloc::Error::Overflow)
        );
    });
}

#[test]
fn submit_flight_vacancies() {
    for reverse in [false, true] {
        Seed::scope(&mut Store::new(), |seed, store| {
            let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
            let [slots] = builder.try_batch::<1, ()>([2]).expect("pair").groups();
            let [left, right] = [0; 2].map(|_| slots.try_vacancy().expect("distinct"));
            assert!(matches!(slots.try_vacancy(), Err(Vacancy::Full)));
            if reverse {
                drop((right, left));
            } else {
                drop((left, right));
            }
            let both = [1, 2].map(|n| slots.try_vacancy().expect("returned").reserve(n, &port));
            let keys = both.each_ref().map(|claim| claim.wire().expose());
            assert_eq!(keys, if reverse { [8, 9] } else { [9, 8] });
        });
    }
}

#[test]
fn submit_flight_orders() {
    for early in [false, true] {
        for detach in [false, true] {
            Seed::scope(&mut Store::new(), |seed, store| {
                let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
                let drain = builder.drain();
                let [slots] = builder.try_batch::<1, ()>([1]).expect("group").groups();
                for raw in [8, 16, 24] {
                    let wire = Wire::from_exposed(raw).expect("current");
                    let stale =
                        Wire::from_exposed(if raw == 8 { 24 } else { raw - 8 }).expect("other");
                    let wrong = Wire::from_exposed(raw + 1).expect("index");
                    let bind = || port.bind(&drain, wire);
                    assert!(bind().is_none());
                    let claim = slots.try_vacancy().expect("available").reserve(23, &port);
                    assert_eq!(claim.wire(), wire);
                    assert!(port.bind(&drain, stale).is_none());
                    assert!(port.bind(&drain, wrong).is_none());
                    {
                        let (ticket, bound) = if early {
                            let bound = bind().expect("reserved");
                            (claim.commit(), bound)
                        } else {
                            (claim.commit(), bind().expect("committed"))
                        };
                        assert!(bind().is_none());
                        drop(bound);
                        assert_eq!(bind().expect("abandoned").more(), 23);
                        assert!(ticket.is_pending());
                        let done = bind().expect("replay").terminal();
                        assert!(!ticket.is_pending());
                        assert!(bind().is_none());
                        if detach {
                            drop(ticket);
                            assert_eq!((done.wire(), done.value()), (wire, 23));
                        } else {
                            drop(done);
                            assert_eq!((ticket.wire(), ticket.value()), (wire, 23));
                        }
                        assert!(bind().is_none());
                        assert!(matches!(slots.try_vacancy(), Err(Vacancy::Full)));
                    }
                    assert!(bind().is_none());
                }
                assert!(matches!(slots.try_vacancy(), Err(Vacancy::NoIdentity)));
            });
        }
    }
}

#[test]
fn submit_flight_residual() {
    Seed::scope(&mut Store::new(), |seed, store| {
        let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
        let drain = builder.drain();
        let [slots] = builder.try_batch::<1, ()>([1]).expect("group").groups();
        let work = Tracker::begin();
        let held = slots.try_vacancy().expect("first").reserve(13, &port);
        let first = held.wire();
        let bound = port.bind(&drain, first).expect("before commit");
        drop(held);
        assert!(!drain.is_pending());
        assert!(port.bind(&drain, first).is_none());
        assert!(matches!(slots.try_vacancy(), Err(Vacancy::Full)));
        assert_eq!((bound.wire(), bound.value()), (first, 13));
        drop(bound);
        assert!(port.bind(&drain, first).is_none());

        for (attached, raw) in [(true, 16), (false, 24)] {
            let claim = slots.try_vacancy().expect("reused").reserve(17, &port);
            let wire = claim.wire();
            assert_eq!(wire.expose(), raw);
            let kept = attached.then_some(claim.commit());
            assert!(drain.is_pending());
            for _ in 0..2 {
                assert_eq!(port.bind(&drain, wire).expect("more").more(), 17);
                assert!(drain.is_pending());
                assert!(matches!(slots.try_vacancy(), Err(Vacancy::Full)));
            }
            assert_eq!(port.bind(&drain, wire).expect("last").last(), 17);
            assert!(!drain.is_pending());
            assert!(port.bind(&drain, wire).is_none());
            if let Some(ticket) = kept {
                assert!(!ticket.is_pending());
                assert!(matches!(slots.try_vacancy(), Err(Vacancy::Full)));
            }
        }
        assert!(matches!(slots.try_vacancy(), Err(Vacancy::NoIdentity)));
        work.finish().assert_idle();
    });
}

#[test]
fn submit_flight_reset() -> Result<(), Vacancy> {
    let mut store = Store::new();
    let old = Seed::scope(&mut store, |seed, store| {
        let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
        let [slots] = builder.try_batch::<1, ()>([1]).expect("group").groups();
        let ticket = slots.try_vacancy()?.reserve(1, &port).commit();
        let wire = ticket.wire();
        let drain = builder.drain();
        assert!(drain.is_pending());
        mem::forget((ticket, slots, drain, builder, port));
        Ok::<_, Vacancy>(wire)
    })?;
    Seed::scope(&mut store, |seed, store| {
        let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
        let drain = builder.drain();
        assert!(!drain.is_pending());
        assert!(port.bind(&drain, old).is_none());
        let [slots] = builder.try_batch::<1, ()>([1]).expect("new").groups();
        let claim = slots.try_vacancy()?.reserve(2, &port);
        assert_eq!(claim.wire(), old);
        assert_eq!(port.bind(&drain, old).expect("same bits").last(), 2);
        assert!(!claim.commit().is_pending());
        Ok(())
    })
}

#[test]
fn submit_flight_reenter() -> Result<(), Vacancy> {
    Seed::scope(&mut Store::new(), |seed, store| {
        let (mut builder, port) = store.begin::<_, Receipt<'_, '_>, ()>(seed.token());
        let drain = builder.drain();
        let [slots] = builder.try_batch::<1, ()>([1]).expect("group").groups();
        let ticket = slots.try_vacancy()?.reserve(31, &port).commit();
        let outer = Receipt::Nested(ticket.wire(), &port, &drain);
        assert!(port.bind(&drain, outer).is_none());
        assert!(!ticket.is_pending());
        Ok(())
    })
}

#[test]
fn submit_flight_growth() {
    let mut state = (Store::new(), Cell::new(Some(0)));
    Seed::scope(&mut state, |seed, (store, drops)| {
        let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
        let drain = builder.drain();
        let (spare, mut group) = builder.try_batch::<2, Owner>([1, 1]).expect("pair").split();
        drop(spare);
        Seed::scope(&mut group, |seed, group| {
            let (place, slot) = group.place(seed).expect("first");
            let owner = slot.insert(Owner {
                drops: Counted(&*drops),
                value: 5,
            });
            let staged = place.stage(11, owner, &port.issue());
            let bound = port.bind(&drain, staged.wire()).expect("early");
            drop(staged);
            assert_eq!(drops.get(), Some(1));
            assert!(matches!(group.take(bound.terminal()), Ok(None)));
        });
        let (wire, native) = Seed::scope(&mut group, |seed, group| {
            let (place, slot) = group.place(seed).expect("second");
            assert_eq!(place.index::<7>().get(), 1);
            let owner = slot.insert(Owner {
                drops: Counted(&*drops),
                value: 7,
            });
            let mut staged = place.stage(13, owner, &port.issue());
            let wire = staged.wire();
            let native = ptr::from_mut(&mut staged.backing().value);
            staged.commit();
            (wire, native)
        });
        for allowed in 0..2 {
            let (failed, activity) = Tracker::activity(|| {
                Tracker::fail_after(allowed, || builder.try_batch::<2, u32>([1, 6]).err())
            });
            assert_eq!(failed, Some(alloc::Error::Exhausted));
            assert_eq!(activity.allocated_bytes, activity.deallocated_bytes);
            Tracker::assert_idle(|| {
                drop(builder.try_batch::<1, ()>([1]).expect("restored").groups());
            });
            assert_eq!(port.bind(&drain, wire).expect("preserved").more(), 13);
        }
        let (_, mut other) = builder.try_batch::<2, u32>([1, 6]).expect("retry").split();
        unsafe { *native = 23 };
        let done = port
            .bind(&drain, wire)
            .expect("relocated directory")
            .terminal();
        let done = other.take(done).err().expect("wrong group");
        assert_eq!((done.wire(), done.value()), (wire, 13));
        let Ok(Some(owner)) = group.take(done) else {
            panic!("matching group");
        };
        assert_eq!(ptr::from_ref(&owner.value), native.cast_const());
        assert_eq!(owner.value, 23);
        drop(owner);
        assert_eq!(drops.get(), Some(2));
    });
}

#[test]
fn submit_flight_output() -> Result<(), Vacancy> {
    Seed::scope(&mut Store::new(), |seed, store| {
        let (mut builder, mut port) = store.begin::<_, Wire, ()>(seed.token());
        let drain = builder.drain();
        let (mut plain, mut group) = builder.try_batch::<2, u64>([1, 1]).expect("pair").outputs();
        let mut other = builder.try_batch::<1, u64>([1]).expect("one").output();
        let work = Tracker::begin();
        let aborted = group.try_vacancy()?.fill(1, 0, &port).wire();
        assert!(port.bind(&drain, aborted).is_none());
        let mut staged = group.try_vacancy()?.fill(2, 7, &port);
        let native = ptr::from_mut(staged.backing());
        let wire = staged.wire();
        let ticket = group.take(staged.ticket()).err().expect("pending");
        assert_eq!(port.bind(&drain, wire).expect("shot").more(), 2);
        let ticket = group.take(ticket).err().expect("more");
        let mut moved = group;
        unsafe { *native = 13 };
        assert_eq!(port.bind(&drain, wire).expect("done").last(), 2);
        let ticket = other.take(ticket).err().expect("foreign");
        assert_eq!(
            moved.take(ticket).ok().map(|v| (ptr::from_ref(v), *v)),
            Some((native.cast_const(), 13))
        );
        let staged = moved.try_vacancy()?.fill(3, 17, &port);
        let wire = staged.wire();
        drop(staged.ticket());
        assert!(matches!(moved.try_vacancy(), Err(Vacancy::Full)));
        assert_eq!(port.bind(&drain, wire).expect("released").last(), 3);
        assert!(matches!(moved.try_vacancy(), Err(Vacancy::NoIdentity)));
        let ticket = other.try_vacancy()?.fill(4, 19, &port).ticket();
        let held = port.bind(&drain, ticket.wire()).expect("held");
        let unit = plain.try_vacancy()?.reserve(5, &port).commit();
        let _stop = port.stop(&drain, ());
        assert_eq!(plain.take(unit).ok(), Some(&()));
        let output = other.take(ticket).ok();
        assert_eq!(held.last(), 4);
        assert_eq!(output, Some(&19));
        let multi = other.try_vacancy()?.reserve(6, &port).commit();
        assert_eq!(port.bind(&drain, multi.wire()).expect("multi").last(), 6);
        drop(plain.take(multi).err().expect("foreign unit"));
        let lost = other.try_vacancy()?.fill(7, 23, &port).ticket();
        let wire = lost.wire();
        mem::forget(lost);
        assert_eq!(port.bind(&drain, wire).expect("detached").last(), 7);
        assert!(matches!(other.try_vacancy(), Err(Vacancy::Full)));
        work.finish().assert_idle();
        Ok(())
    })
}

#[test]
fn submit_flight_retire() {
    let mut state = (Store::new(), Cell::new(Some(0)));
    Seed::scope(&mut state, |seed, (store, drops)| {
        let (mut builder, mut port) = store.begin::<_, Wire, ()>(seed.token());
        let drain = builder.drain();
        let (empty, mut group) = builder.try_batch([0, 5]).expect("pair").split();
        assert!(matches!(empty.try_vacancy(), Err(Vacancy::Full)));
        Seed::scope(&mut group, |seed, group| {
            let (place, _) = group.place(seed).expect("unfilled");
            let raw = 8 | u64::from(place.index::<7>().get());
            mem::forget(place);
            let wire = Wire::from_exposed(raw).expect("generation one");
            assert!(port.bind(&drain, wire).is_none());
        });
        let Grants(wires) = Grants::try_new(&mut group, &port, drops).expect("grants");
        let [first, second, third, _] = wires;
        let held = port.bind(&drain, first).expect("held").terminal();
        drop(port.bind(&drain, second).expect("abandoned").terminal());
        let bound = port.bind(&drain, third).expect("outstanding");
        let stop = port.stop(&drain, ());
        assert!(!drain.is_pending());
        let mut walk = group.retire(&stop);
        assert_eq!(walk.next().expect("partial").0, 1);
        assert_eq!(drops.get(), Some(1));
        assert!(group.retire(&stop).map(|entry| entry.0).eq([2, 3, 4]));
        assert_eq!(drops.get(), Some(4));
        assert_eq!((held.wire(), held.value()), (first, 1));
        assert!(matches!(group.take(held), Ok(None)));
        assert_eq!((bound.wire(), bound.value()), (third, 3));
        assert!(matches!(group.take(bound.terminal()), Ok(None)));
        assert_eq!(group.retire(&stop).count(), 0);
        for wire in wires {
            assert!(port.bind(&drain, wire).is_none());
        }
    });
    assert_eq!(state.1.get(), Some(4));
}

#[test]
fn submit_flight_drop() {
    let mut state = (Store::new(), Cell::new(Some(0)));
    Seed::scope(&mut state, |seed, (store, drops)| {
        let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
        let drain = builder.drain();
        let (_, mut group) = builder.try_batch([0, 5]).expect("pair").split();
        Seed::scope(&mut group, |seed, group| {
            mem::forget(group.place(seed).expect("unfilled").0);
        });
        let Grants([first, second, ..]) =
            Grants::try_new(&mut group, &port, drops).expect("grants");
        let held = port.bind(&drain, first).expect("held").terminal();
        drop(group);
        assert_eq!(drops.get(), Some(1));
        assert_eq!(held.value(), 1);
        assert_eq!(port.bind(&drain, second).expect("pending").last(), 2);
    });
    assert_eq!(state.1.get(), Some(1));
}

#[test]
fn submit_flight_layout() {
    Seed::scope(&mut Store::new(), |seed, store| {
        let (mut builder, port) = store.begin::<_, Wire, ()>(seed.token());
        let drain = builder.drain();
        drop(
            builder
                .try_batch::<2, [AlignedZst; 0]>([5, 3])
                .expect("fits")
                .split(),
        );
        assert_eq!(
            builder.try_batch::<2, ()>([5, 3]).err(),
            Some(alloc::Error::Overflow)
        );
        let (slots, mut group) = Tracker::assert_idle(|| {
            builder
                .try_batch::<2, AlignedZst>([5, 3])
                .expect("reuse")
                .split()
        });
        let wire = Seed::scope(&mut group, |seed, group| {
            let (place, slot) = group.place(seed).expect("aligned");
            let mut staged = place.stage(1, slot.insert(AlignedZst), &port.issue());
            let wire = staged.wire();
            assert!(ptr::from_mut(staged.backing()).is_aligned());
            staged.commit();
            wire
        });
        let done = port.bind(&drain, wire).expect("typed unit").terminal();
        assert!(matches!(group.take(done), Ok(Some(_))));
        let claims = [0; 5].map(|_| slots.try_vacancy().expect("issued"));
        assert!(matches!(slots.try_vacancy(), Err(Vacancy::Full)));
        drop(claims);
    });
}

#[test]
fn submit_flight_cancel() {
    Seed::scope(&mut Store::new(), |seed, store| {
        let (mut builder, mut port) = store.begin::<_, Wire, ()>(seed.token());
        let drain = builder.drain();
        let (_, mut group) = builder.try_batch::<2, u8>([0, 1]).expect("pair").split();
        let old = Seed::scope(&mut group, |seed, group| {
            let (place, slot) = group.place(seed).expect("first");
            place.stage(11, slot.insert(13), &port.issue()).key()
        });
        assert_eq!(drain.pending(&old), None);
        for stop in [false, true] {
            let key = Seed::scope(&mut group, |seed, group| {
                let (place, slot) = group.place(seed).expect("reused");
                let staged = place.stage(17, slot.insert(19), &port.issue());
                let key = staged.key();
                staged.commit();
                key
            });
            let _extra = builder.try_batch::<1, ()>([7]).expect("growth").groups();
            assert_eq!(drain.pending(&old), None);
            assert_eq!(drain.pending(&key), Some(17));
            let bound = port.bind(&drain, key.wire()).expect("delivery");
            assert_eq!(drain.pending(&key), Some(17));
            assert!(port.bind(&drain, key.wire()).is_none());
            if stop {
                let _stop = port.stop(&drain, ());
                assert_eq!(drain.pending(&key), None);
            }
            let done = bound.terminal();
            assert_eq!(drain.pending(&key), None);
            let Ok(Some(owner)) = group.take(done) else {
                panic!("attachment");
            };
            assert_eq!(*owner, 19);
        }
    });
}
