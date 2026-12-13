pub mod common;

use common::{alloc::system::Tracker, depot::queue::Fair};
use o3::{
    base::cell::{brand, region},
    depot::{
        self,
        arena::slab::Vacancy,
        queue::{
            links,
            pool::{
                Plan,
                fair::{
                    self,
                    credit::{
                        Backing, Cursor, Denied, Items, Payloads, Pending, Permission, Record,
                    },
                },
            },
        },
    },
    mem::credit::fair::{Axis, Cause},
};
use std::{mem::MaybeUninit, num::NonZero};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

const FULL: Cause<usize> = Cause::Exhausted {
    axis: Axis::ALL[0],
    required: 1,
    available: 0,
};

fn exhausted<const N: usize>(lanes: [fair::raw::Binding<'_, '_, u64>; N]) {
    for lane in lanes {
        assert_eq!(lane.reserve().err(), Some(FULL));
    }
}

#[test]
fn plan_bounds() {
    use fair::Error;

    let limit = u32::MAX as usize;
    for capacity in [0, 1, limit, usize::MAX] {
        assert_eq!(
            Plan::fair(capacity, 0).err(),
            Some(Error::ZeroLanes { capacity })
        );
    }
    for lanes in [1, 2, limit].into_iter().chain(limit.checked_add(1)) {
        let capacity = lanes - 1;
        assert_eq!(
            Plan::fair(capacity, lanes).err(),
            Some(Error::TooFewSlots { capacity, lanes })
        );
    }
    for lanes in [1, limit / 2, limit] {
        Plan::fair(limit, lanes).expect("maximum capacity");
        if lanes != limit {
            Plan::fair(lanes, lanes).expect("one slot per lane");
        }
    }
    if let Some(overflow) = limit.checked_add(1) {
        for capacity in [overflow, usize::MAX] {
            for lanes in [1, limit, capacity] {
                assert!(
                    matches!(Plan::fair(capacity, lanes), Err(Error::Capacity(error)) if error.requested() == capacity)
                );
            }
        }
    }
}

#[test]
fn settles_permits() {
    region::Seed::scope(&mut (), |seed, ()| {
        let mut token = seed.token();
        let plan = Plan::fair(2, 1).expect("two slots");
        let lanes = fair::Lanes::<u64>::try_new(plan, &token).expect("lanes");
        let lane = lanes.bind(0).expect("only lane");
        let first = lane.reserve().expect("private");
        let second = lane.reserve().expect("shared");
        exhausted([lane]);
        drop(first);
        second.insert::<false, 0>(&mut token, 7);
        {
            let (front, _) = lane.split_front(&mut token).expect("head");
            let _unused = lane.reserve().expect("refunded");
            assert_eq!(*front.get(), 7);
        }
        assert_eq!(lane.view(&token).front(), Some(&7));

        let target = token.bind(MaybeUninit::uninit());
        let (front, cells) = lane.split_front(&mut token).expect("retained head");
        let permit = front.take_into::<u64, 0>(cells.borrow_mut(&target));
        assert_eq!(unsafe { target.into_inner().assume_init() }, 7);
        assert_eq!(lane.view(&token).len(), 0);
        permit.insert::<false, 0>(&mut token, 9);
        assert_eq!(lane.take_front(&mut token).expect("republished").0, 9);
        let values = [11, 13];
        for value in values {
            lane.reserve()
                .expect("reused")
                .insert::<false, 0>(&mut token, value);
        }
        for expected in values {
            assert_eq!(lane.take_front(&mut token).expect("fifo").0, expected);
        }
        assert!(lane.front_entry(&mut token).is_none());
    });
}

#[test]
fn protects_idle_lanes() {
    for first in 0..3 {
        region::Seed::scope(&mut (), |seed, ()| {
            let mut token = seed.token();
            let plan = Plan::fair(5, 3).expect("two shared");
            let lanes = fair::Lanes::try_new(plan, &token).expect("lanes");
            let indices = [first, (first + 1) % 3, (first + 2) % 3];
            let [a, b, c] = indices.map(|i| lanes.bind(i).expect("lane"));
            assert_eq!([a.index(), b.index(), c.index()], indices);
            for value in [21, 22, 23] {
                a.reserve()
                    .expect("leader")
                    .insert::<false, 0>(&mut token, value);
            }
            exhausted([a]);
            {
                let second = b.reserve().expect("protected");
                let _third = c.reserve().expect("protected");
                second.insert::<false, 0>(&mut token, 31);
            }
            exhausted([a]);
            {
                let detached = a.take_front(&mut token).expect("leader");
                assert_eq!(detached.0, 21);
                exhausted([a]);
                c.reserve()
                    .expect("protected")
                    .insert::<false, 0>(&mut token, 41);
                exhausted([c]);
            }
            c.reserve()
                .expect("refunded")
                .insert::<false, 0>(&mut token, 42);
            for (lane, expected) in [(a, 22), (c, 41), (b, 31), (c, 42), (a, 23)] {
                assert_eq!(lane.take_front(&mut token).expect("fifo").0, expected);
            }
            for lane in [a, b, c] {
                assert_eq!(lane.view(&token).len(), 0);
                let _permits = [lane; 3].map(|row| row.reserve().expect("refunded"));
                exhausted([lane]);
            }
        });
    }
}

#[test]
fn fair_keeps_allocation() {
    region::Seed::scope(&mut (), |seed, ()| {
        let mut token = seed.token();
        let plan = Plan::fair(4, 1).expect("one lane");
        let (created, alloc) = Tracker::measure(|| fair::Lanes::<u64, u64>::try_new(plan, &token));
        assert_eq!(alloc, [1, 96, 0, 0]);
        let freed = {
            let lanes = created.expect("lanes");
            assert_eq!(lanes.capacity().get(), 1);
            let source = unsafe { depot::raw::Proof::physical(&lanes, 0) };
            let lane = fair::raw::Binding::from_source(source);
            Tracker::assert_idle(|| {
                let first = lane.reserve().expect("private");
                let value = first.state_mut(&mut token);
                let _second = lane.reserve().expect("concurrent");
                *value += 1;
                assert_eq!(*value, 1);
                first.insert::<false, 0>(&mut token, 11u64);
                let (value, permit) = lane.take_front(&mut token).expect("published");
                permit.insert::<false, 0>(&mut token, value + 2);
                assert_eq!(lane.take_front(&mut token).expect("republished").0, 13);
            });
            Tracker::begin()
        };
        freed.assert_freed(1, 96);
    });
}

#[test]
fn fair_preserves_order() {
    region::Seed::scope(&mut (), |seed, ()| {
        let mut token = seed.token();
        let plan = Plan::fair(4, 2).expect("two shared");
        let lanes = fair::Lanes::try_new(plan, &token).expect("lanes");
        let pair @ [left, right] = [0, 1].map(|i| lanes.bind(i).expect("lane"));
        Tracker::assert_idle(|| {
            let order = [(left, 11), (left, 22), (left, 33), (right, 44)];
            for (lane, value) in order {
                lane.reserve()
                    .expect("credit")
                    .insert::<false, 0>(&mut token, value);
            }
            let (value, permit) = left.take_front(&mut token).expect("head");
            assert_eq!(value, 11);
            exhausted(pair);
            permit.insert::<true, 0>(&mut token, value);
            exhausted(pair);
            for expected in [11, 22, 33] {
                assert_eq!(left.take_front(&mut token).expect("fifo").0, expected);
            }
            assert_eq!(left.view(&token).len(), 0);
            assert_eq!(right.take_front(&mut token).expect("peer").0, 44);
            let _refunds = order.map(|(lane, _)| lane.reserve().expect("refunded"));
            exhausted(pair);
        });
    });
}

type Store<'d> = Backing<'d, Record<u8, (), ()>, (), Items<(), [usize; 2], false>>;
type Rows<'d> = Fair<'d, Record<u8, (), ()>, (), (), [usize; 2]>;

fn empty() -> Payloads {
    Payloads::new([0; 3], [0; 3], [0; 3])
}

#[test]
fn allocates_at_bind() {
    region::Seed::scope(&mut (), |seed, ()| {
        let (seed, path) = seed.split();
        let (_, (_, issue)) = brand::Identity::claim(seed);
        let plan = Plan::fair(3, 2).expect("one shared");
        let (scope, _) = links::raw::Scope::new(plan.lane_count(), path);
        let backing = Store::try_items(plan, empty()).expect("backing");
        let result = Tracker::fail_after(0, || backing.bind(&issue, scope));
        assert!(matches!(result, Err(o3::alloc::Error::Exhausted)));
    });
}

#[test]
fn fair_paired_issuer() {
    region::Seed::scope(&mut (), |seed, ()| {
        let Fair(mut gate, mut issue, mut owner) =
            Rows::try_new(seed, 3, 2, empty()).expect("one shared");
        let one = Plan::fair(1, 1).expect("single");
        let wrong = fair::Lanes::<u8>::try_new(one, &gate).expect("short");
        assert!(wrong.bind(1).is_none());
        assert_eq!(owner.pair(wrong).err(), Some(NonZero::<u32>::MIN));
        let plan = Plan::fair(2, 2).expect("no shared");
        let peers = owner
            .pair(fair::Lanes::<u8>::try_new(plan, &gate).expect("peers"))
            .expect("same extent");
        let [a, b] = [0, 1].map(|i| owner.try_route(i).expect("lane"));
        assert!(a.group::<2>().is_err());
        assert!(matches!(
            owner.try_ready(&mut issue).expect("vacant").select(&peers),
            Ok(None)
        ));
        a.activate();
        b.activate();
        let taken = peers.binding(a.key()).reserve().expect("first busy");
        let (permit, slot) = owner
            .try_ready(&mut issue)
            .expect("vacant")
            .select(&peers)
            .expect("second free")
            .expect("selected");
        assert_eq!(permit.key().index(), b.index());
        let grant = permit
            .cancel()
            .probe(b.key())
            .ok()
            .expect("retry")
            .try_commit()
            .expect("approved");
        let _first = grant.register(&mut gate, Record::new(3, (), ()));
        slot.insert::<false, 0>(&mut gate, 3);
        assert_eq!(peers.binding(b.key()).view(&gate).front(), Some(&3));
        drop(taken);
        let mut out = MaybeUninit::uninit();
        let group = a.group::<1>().expect("pair");
        let slot = group.reserve(&mut issue).expect("both").publish(
            &mut gate,
            &mut out,
            ([1].into(), ()),
            Record::new(2, (), ()),
        );
        let mut cursor = Cursor::new(slot);
        let first = cursor.current().expect("pending").1.get().ordinal();
        assert_eq!(cursor.current().expect("retry").1.take().ordinal(), first);
        assert_ne!(cursor.current().expect("last").1.take().ordinal(), first);
        assert!(cursor.current().is_none());
        assert!(matches!(
            Permission::new(b, &mut issue).try_commit(),
            Err(Denied::Full { .. })
        ));
        let mut next = 0;
        for tag in [1, 2, 3] {
            assert_eq!(owner.pop_tag(&mut next), Some(tag));
        }
        assert_eq!(owner.pop_tag(&mut next), None);
    });
}

#[test]
fn fair_entries_refund() {
    region::Seed::scope(&mut (), |seed, ()| {
        let Fair(mut token, mut issue, owner) =
            Rows::try_new(seed, 2, 1, empty()).expect("two slots");
        let lane = owner.try_route(0).expect("lane");
        let single = lane.group::<0>().expect("single");
        let first = single
            .reserve(&mut issue)
            .expect("first terminal")
            .register(&mut token, Record::new(7, (), ()));
        let next = owner
            .try_ready(&mut issue)
            .expect("free slot")
            .probe(lane.key())
            .ok()
            .expect("covered by shared credit");
        assert_eq!(owner.inflight().get(), 1);
        assert_eq!(
            lane.front(&mut token).expect("head").split().0.pop().1,
            Some(7)
        );
        assert!(first.retire(&mut token).complete().is_some());
        assert_eq!(owner.inflight().get(), 0);
        let second = next.commit().register(&mut token, Record::new(8, (), ()));
        let third = single
            .reserve(&mut issue)
            .expect("shared slot remains free")
            .register(&mut token, Record::new(9, (), ()));
        assert_eq!(owner.inflight().get(), 2);
        for (receipt, tag) in [(second, 8), (third, 9)] {
            assert_eq!(
                lane.front(&mut token).expect("head").split().0.pop().1,
                Some(tag)
            );
            let freed = receipt.retire(&mut token).complete().expect("released");
            assert_eq!(freed.index(), lane.index());
        }
        assert_eq!(owner.inflight().get(), 0);
        assert!(!owner.has_work());
    });
}

#[test]
fn fair_entries_group() {
    region::Seed::scope(&mut (), |seed, ()| {
        let Fair(mut token, mut issue, owner) =
            Rows::try_new(seed, 4, 2, empty()).expect("two shared");
        let plan = Plan::fair(2, 2).expect("one permit per lane");
        let peers = owner
            .pair(fair::Lanes::<u8>::try_new(plan, &token).expect("peers"))
            .expect("equal lane counts");
        let [a, b] = [0, 1].map(|i| owner.try_route(i).expect("lane"));
        a.activate();
        b.activate();
        let pending = b
            .group::<2>()
            .expect("triple")
            .reserve(&mut issue)
            .expect("three entries");
        assert_eq!(owner.inflight().get(), 3);
        drop(pending);
        assert_eq!(owner.inflight().get(), 0);
        let mut batch = Pending::new();
        a.group::<2>()
            .expect("triple")
            .reserve(&mut issue)
            .expect("cancelled group returned all slots")
            .publish_into(
                &mut token,
                &mut batch,
                ([1, 2].into(), ()),
                Record::new(3, (), ()),
            );
        assert!(matches!(
            b.group::<1>().expect("pair").reserve(&mut issue),
            Err(Denied::Full { len, capacity: 4 }) if len.get() == 3
        ));
        let lane = peers.binding(b.key());
        let blocked = lane.reserve().expect("sole permit");
        assert_eq!(
            owner
                .try_ready(&mut issue)
                .expect("ready")
                .select(&peers)
                .err(),
            Some(FULL)
        );
        drop(blocked);
        let (approval, permit) = owner
            .try_ready(&mut issue)
            .expect("ready")
            .select(&peers)
            .expect("permit released")
            .expect("idle lane remains protected");
        assert_eq!(approval.key().index(), b.index());
        let ready = approval
            .cancel()
            .probe(a.key())
            .err()
            .expect("no shared slot");
        let last = ready
            .probe(b.key())
            .ok()
            .expect("retry with the same issuer")
            .commit()
            .register(&mut token, Record::new(4, (), ()));
        permit.insert::<false, 0>(&mut token, 4u8);
        assert_eq!(lane.view(&token).front(), Some(&4));
        assert!(matches!(owner.try_ready(&mut issue), Err(Vacancy::Full)));
        let (end, members) = batch.split().expect("published");
        let mut members = members.into_iter();
        let first = members.next().expect("first");
        let second = members.next().expect("second");
        for (receipt, tag, left, right) in [
            (first, 1, 2, 1),
            (last, 4, 2, 0),
            (second, 2, 1, 0),
            (end, 3, 0, 0),
        ] {
            let route = receipt.route();
            assert_eq!(
                route.front(&mut token).expect("head").split().0.pop().1,
                Some(tag)
            );
            let freed = receipt.retire(&mut token).complete().expect("released");
            assert_eq!(freed.index(), route.index());
            assert_eq!(
                (a.depth(&token).get(), b.depth(&token).get()),
                (left, right)
            );
            assert_eq!(owner.inflight().get(), left + right);
        }
        assert!(!owner.has_work());
        assert!(a.group::<2>().expect("triple").reserve(&mut issue).is_ok());
    });
}
