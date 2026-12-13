pub mod common;

use std::{cell::Cell, mem::MaybeUninit, num::NonZero};

use common::{
    alloc::system::Tracker,
    buffer::{Counted, domain::Capacity},
};
use o3::{
    base::cell::region,
    buffer::{
        Residency as _, View,
        hold::{self, raw::Retain as _},
        resident::{
            self,
            staging::{self, reserve},
            write,
        },
        storage::{self, alloc::Error::Allocation},
        write::{Sink as _, consume::Consume as _},
    },
    mem::slot,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn keeps_copy_authority() {
    let mut domains = [resident::Domain::new(), resident::Domain::new()];
    region::Seed::scope(&mut domains, |seed, [first, second]| {
        let (seed, key) = seed.split();
        let first = first.try_budget(4, seed).expect("first authority").any();
        let second = second.try_budget(4, key).expect("second authority");
        let retain = hold::Retention::<storage::Shared<resident::State<'_>>>::default();
        assert!(matches!(retain.budget(), Err(resident::BindError::Unbound)));
        let (empty, activity) = Tracker::activity(|| retain.try_copy(&[]));
        assert!(empty.expect("empty copy needs no authority").is_empty());
        activity.assert_idle();
        assert!(matches!(
            retain.try_copy(b"body"),
            Err(hold::CopyError::Authority(resident::BindError::Unbound))
        ));
        let retain = Tracker::assert_idle(|| hold::Retention::bound(first));
        assert_eq!((first.resident(), second.resident()), (0, 0));
        let copy = retain
            .try_copy(b"body")
            .expect("original authority survives rejection");
        assert_eq!(copy.as_ref(), b"body");
        assert_eq!((first.resident(), second.resident()), (4, 0));
        drop(copy);
        assert_eq!(first.resident(), 0);

        let mut source = Counted {
            bytes: *b"abc",
            reads: Cell::new(Some(0)),
        };
        let mut place = MaybeUninit::uninit();
        let copied = View::new(&source)
            .try_get(1..3)
            .expect("selected bytes")
            .try_hold(
                retain.budget().expect("bound authority"),
                hold::Policy::new(1, 2),
                slot::Vacant::new(&mut place),
            )
            .expect("copy from observed source")
            .into_inner();
        source.bytes.fill(0);
        assert_eq!(source.reads.get(), Some(1));
        assert_eq!(copied.as_ref(), b"bc");
        assert_eq!((first.resident(), second.resident()), (2, 0));
        drop(copied);
        assert_eq!(first.resident(), 0);
    });
}

#[test]
fn rejects_short_selection() {
    Capacity(2).scope(|budget| {
        let budget = budget.any();
        let source = Counted {
            bytes: *b"abc",
            reads: Cell::new(Some(0)),
        };
        let view = View::new(&source);
        let mut place = MaybeUninit::<storage::Owned<resident::Budget<'_>>>::uninit();
        let activity = Tracker::begin();
        let cause = Counted::try_copy(
            view.try_get(1..2).expect("one byte"),
            budget,
            slot::Vacant::new(&mut place),
        )
        .err()
        .expect("short selection");
        activity.finish().assert_idle();
        assert!(
            matches!(cause, hold::Error::Range(e) if (e.start(), e.end(), e.len()) == (0, 2, 1))
        );
        assert_eq!(budget.resident(), 0);
        let copy = Counted::try_copy(
            view.try_get(0..2).expect("two bytes"),
            budget,
            slot::Vacant::new(&mut place),
        )
        .expect("same destination")
        .into_inner();
        assert_eq!(copy.as_ref(), b"ab");
        assert_eq!(source.reads.get(), Some(1));
    });
}

#[test]
fn preserves_copy_failure() {
    Capacity(4).scope(|budget| {
        let budget = budget.any();
        let retain = hold::Retention::bound(budget);
        let copy = retain.try_copy(b"abc").expect("initial copy");
        assert!(matches!(
            retain.try_copy(b"de"),
            Err(hold::CopyError::Resident(resident::AllocError::Budget(cause)))
                if cause.into_parts() == (NonZero::<usize>::MIN.saturating_add(1), 1)
        ));
        let failed = Tracker::fail_after(0, || retain.try_copy(b"d"));
        assert!(matches!(
            failed,
            Err(hold::CopyError::Resident(resident::AllocError::Exhausted(
                o3::alloc::Exhausted
            )))
        ));
        assert_eq!(copy.as_ref(), b"abc");
        assert_eq!(budget.resident(), 3);
        drop(copy);
        assert_eq!(budget.resident(), 0);
    });

    let retain = hold::Retention::<storage::Shared>::default();
    let failed = Tracker::fail_after(0, || retain.try_copy(b"body"));
    assert!(matches!(
        failed,
        Err(hold::CopyError::Storage(storage::AllocError::Alloc(
            Allocation(o3::alloc::Exhausted)
        )))
    ));
    let mut source = *b"body";
    let copy = retain.try_copy(&source).expect("plain copy");
    source.fill(0);
    assert_eq!(copy.as_ref(), b"body");
}

#[test]
fn shrinks_empty() {
    Capacity(16).scope(|budget| {
        let budget = budget.any();
        let result = storage::Owned::try_allocate(budget, 16);
        let mut empty = result.expect("the budget must admit sixteen bytes");
        assert_eq!(budget.resident(), 16);
        empty
            .try_compact()
            .as_ref()
            .expect("required fixture outcome");
        assert_eq!(empty.capacity(), 0);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn narrows_owned() {
    let result = storage::Shared::try_copy(b"topology");
    let bytes = result.expect("the topology bytes must allocate");
    let ptr = bytes.as_ref().as_ptr();
    Capacity(0).scope(|budget| {
        let budget = budget.any();
        let scoped = Tracker::assert_idle(|| storage::Shared::<resident::State<'_>>::from(bytes));
        assert_eq!(scoped.as_ref(), b"topology");
        assert_eq!(scoped.as_ref().as_ptr(), ptr);
        assert_eq!(scoped.resident(), b"topology".len());
        let owner = scoped.try_detach().expect("independent owner detaches");
        assert_eq!(owner.as_ref(), b"topology");
        assert_eq!(owner.as_ref().as_ptr(), ptr);
        assert_eq!(budget.resident(), 0);
    });
}

#[test]
fn narrows_borrowed_bytes() {
    let bytes = b"borrowed-scoped".to_vec();
    let ptr = bytes.as_ptr();
    Capacity(0).scope(|budget| {
        let budget = budget.any();
        let scoped =
            Tracker::assert_idle(|| storage::Shared::<resident::State<'_>>::from(bytes.as_slice()));
        assert_eq!(scoped.as_ref(), b"borrowed-scoped");
        assert_eq!(scoped.as_ref().as_ptr(), ptr);
        assert_eq!(scoped.resident(), 0);
        assert_eq!(budget.resident(), 0);

        let part = scoped
            .try_clone()
            .expect("borrowed projection must retain its source")
            .project(9..scoped.len())
            .expect("borrowed projection must fit");
        assert_eq!(part.as_ref(), b"scoped");
        assert_eq!(part.resident(), 0);
        let Err(scoped) = scoped.try_detach() else {
            panic!("borrowed owner stays bound");
        };
        assert_eq!(scoped.as_ref().as_ptr(), ptr);
        let owner = storage::Shared::try_copy(scoped.as_ref()).expect("copy borrowed owner");
        assert_eq!(owner.as_ref(), bytes);
        assert_ne!(owner.as_ref().as_ptr(), ptr);
    });
}

#[test]
fn rejects_invalid_domains() {
    let plan = (staging::Plan::new(1, 1)).expect("valid staging capacity");
    assert!(staging::Layout::new(0, plan, 0, 0) == Err(staging::Error::ZeroBuffers));
    assert!(
        matches!(staging::Layout::new(1, plan, usize::MAX, 0), Err(staging::Error::SlotsAdd { buffers, shared }) if buffers.get() == 1 && shared == usize::MAX)
    );
    if usize::BITS > u32::BITS {
        assert!(
            matches!(staging::Layout::new(1, plan, u32::MAX as usize, 0), Err(staging::Error::SlotsTooWide { buffers, shared, .. }) if buffers.get() == 1 && shared == u32::MAX as usize)
        );
    }
}

#[test]
fn matches_resident_formula() {
    let plan = (staging::Plan::new(8, 64)).expect("valid staging capacity");

    let layout = (staging::Layout::new(2, plan, 1, 7)).expect("valid staging capacity");

    assert!(layout.plan() == plan);
    assert_eq!(layout.resident().get(), 24 + 128 + 7);
}

#[test]
fn grows_local_overflow() {
    let plan = (staging::Plan::new(8, 64)).expect("valid staging capacity");

    let layout = (staging::Layout::new(2, plan, 1, 0)).expect("valid staging capacity");

    Capacity(layout.resident().get() + 64).scope(|budget| {
        let pool = (staging::Pool::<()>::try_new(budget.any(), layout))
            .expect("overflow staging pool must fit its budget");
        let mut buf = (staging::Buf::try_from(&pool)).expect("staging pool reference");

        assert_eq!(budget.resident(), 24);
        assert_eq!(buf.resident(), 0);
        buf.write_slice(b"12345678").expect("warm append");
        assert_eq!(buf.resident(), 8);
        assert_eq!(budget.resident(), 24);
        buf.try_consume(8)
            .expect("initialized eight-byte prefix must be consumable");

        buf.write_slice(b"abcdefghijkl").expect("local spill");
        assert_eq!(budget.resident(), 40);
        buf.try_reserve(32).expect("local reserve");
        assert_eq!(buf.as_ref(), b"abcdefghijkl");
        assert_eq!(budget.resident(), 56);
    });
}

#[test]
fn keeps_both_charges() {
    let plan = (staging::Plan::new(8, 64)).expect("valid staging capacity");

    let layout = (staging::Layout::new(1, plan, 1, 0)).expect("valid staging capacity");

    let mut domains = [resident::Domain::new(), resident::Domain::new()];
    region::Seed::scope(&mut domains, |seed, [source, target]| {
        let (seed, leaf) = seed.split();
        let source = source
            .try_budget(layout.resident().get() + 64, leaf)
            .expect("source resident budget")
            .any();
        let target = target.try_budget(12, seed).expect("target resident budget");
        let pool = (staging::Pool::try_account(source, layout))
            .expect("accounted staging pool must fit the source budget");
        let mut buf = (staging::Buf::try_from(&pool)).expect("staging pool reference");

        buf.try_reserve(12).expect("accounted reserve");
        assert_eq!(buf.resident(), 12);
        buf.write_slice(b"abcdefghijkl").expect("accounted append");
        let ptr = buf.as_ref().as_ptr();
        {
            let mut kept = MaybeUninit::<storage::Shared<resident::State<'_>>>::uninit();
            let kept =
                staging::Buf::try_retain(View::new(&buf), target, slot::Vacant::new(&mut kept))
                    .expect("staged bytes must fit the target budget")
                    .into_inner();

            assert_eq!(kept.as_ref().as_ptr(), ptr);
            assert_eq!(target.resident(), 12);
            buf.try_consume(12)
                .expect("initialized staged prefix must be consumable");
            buf.write_slice(b"mnopqrstuvwx")
                .expect("shared replacement");
            assert_eq!(kept.as_ref(), b"abcdefghijkl");
        }
        assert_eq!(target.resident(), 0);
    });
}

#[test]
fn retains_spill_causes() {
    let plan = (staging::Plan::new(8, 16)).expect("valid staging capacity");

    let layout = (staging::Layout::new(1, plan, 0, 0)).expect("valid staging capacity");

    Capacity(layout.resident().get()).scope(|budget| {
        let budget = budget.any();
        let pool = staging::Pool::<()>::try_new(budget, layout).expect("pool fixture must succeed");
        let mut buf = (staging::Buf::try_from(&pool)).expect("staging pool reference");
        buf.write_slice(b"abcdefgh").expect("warm append");
        let ptr = buf.as_ref().as_ptr();
        {
            let charge = (budget.try_charge(16)).expect("charge fixture must succeed");
            assert!(matches!(
                buf.write_slice(b"i"),
                Err(reserve::Error::Spill {
                    source: write::Cause::Capacity(source),
                    error: resident::AllocError::Budget(error),
                }) if source.into_parts() == (NonZero::<usize>::MIN, 0)
                    && error.into_parts() == (NonZero::<usize>::MIN.saturating_add(15), 0)
            ));
            assert_eq!(buf.as_ref(), b"abcdefgh");
            assert_eq!(buf.as_ref().as_ptr(), ptr);
            assert_eq!(budget.resident(), 24);
            assert_eq!(charge.capacity(), 16);
        }
        buf.write_slice(b"i").expect("retry after budget refund");
        assert_eq!(buf.as_ref(), b"abcdefghi");
    });
}
