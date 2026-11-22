pub mod common;

use std::{array, num::NonZero, ptr};

use common::{
    alloc::system::Tracker,
    buffer::{try_item, try_many},
};
use o3::{
    buffer::{self, resident, segments, storage},
    depot::capacity,
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn moves_full_prefix() {
    for prefix in 0..=2 {
        let pool = segments::Pool::try_new(segments::Plan {
            segments: 2 + prefix,
            chains: 1 + usize::from(prefix == 2),
        })
        .expect("exact metadata");
        let mut source: segments::Chain<_> = try_many(&pool).expect("two source owners").into();
        let pointers: [_; 2] =
            array::from_fn(|index| source.segments().nth(index).expect("source owner").as_ptr());
        let mut target = pool.try_chain().expect("target edge");
        for _ in 0..prefix {
            target
                .try_insert(try_item(b"prefix").expect("prefix owner"))
                .as_ref()
                .expect("prefix metadata");
        }
        let (result, activity) = Tracker::measure(|| source.try_move_to(&mut target, source.len()));
        result.expect("whole prefix transfer");
        assert_eq!(activity, [0; 4]);
        assert!(source.is_empty());
        assert_eq!(pool.available().chains, usize::from(prefix == 2));
        let (taken, activity) = Tracker::measure(|| target.try_take(target.len()));
        let taken = taken.expect("whole prefix extraction");
        assert_eq!(activity, [0; 4]);
        assert!(target.is_empty());
        assert!(
            taken
                .segments()
                .skip(prefix)
                .map(|owner| owner.as_ptr())
                .eq(pointers)
        );
        drop(taken);
        assert!(pool.is_idle());
    }
}

#[test]
fn keeps_prefix_failure() {
    for shared in [false, true] {
        let origin = segments::Pool::try_new(segments::Plan {
            segments: 2,
            chains: 0,
        })
        .expect("source pool");
        let other = segments::Pool::try_new(segments::Plan {
            segments: 1,
            chains: 0,
        })
        .expect("target pool");
        let mut source = origin.try_chain().expect("source edge");
        let mut target = if shared { &origin } else { &other }
            .try_chain()
            .expect("target edge");
        source
            .try_insert(try_item(b"source").expect("source owner"))
            .as_ref()
            .expect("source metadata");
        target
            .try_insert(try_item(b"target").expect("target owner"))
            .as_ref()
            .expect("target metadata");
        let pointers = [
            source.contiguous().expect("source bytes").as_ptr(),
            target.contiguous().expect("target bytes").as_ptr(),
        ];
        let shortage = capacity::Shortage {
            requested: NonZero::<usize>::MIN,
            available: 0,
        };
        let error = if shared {
            segments::Error::ChainCapacity(shortage)
        } else {
            segments::Error::SegmentCapacity(shortage)
        };
        let (result, activity) = Tracker::measure(|| source.try_move_to(&mut target, source.len()));
        assert_eq!(result, Err(error));
        assert_eq!(activity, [0; 4]);
        assert_eq!(source.contiguous(), Some(b"source".as_slice()));
        assert_eq!(target.contiguous(), Some(b"target".as_slice()));
        assert_eq!(
            source.contiguous().expect("source bytes").as_ptr(),
            pointers[0]
        );
        assert_eq!(
            target.contiguous().expect("target bytes").as_ptr(),
            pointers[1]
        );
    }
}

#[test]
fn flattens_with_budget() {
    let source = segments::Many::try_from((
        try_item(b"abc").expect("first owner"),
        try_item(b"def").expect("second owner"),
    ))
    .expect("source metadata");
    let pointer = source.front().as_slice().as_ptr();
    let rejected = Tracker::fail_after(0, || segments::Flatten::try_new(source))
        .err()
        .expect("output allocation rejected");
    assert_eq!(
        rejected.error(),
        &storage::AllocError::Exhausted(o3::alloc::Exhausted)
    );
    let (source, _) = rejected.into_parts();
    assert_eq!(source.front().as_slice().as_ptr(), pointer);

    let (copy, allocs) = Tracker::count(|| segments::Flatten::try_new(source));
    assert_eq!(allocs, 1);
    let mut copy = copy.expect("output allocation");
    let (output, allocs) = Tracker::count(|| {
        for budget in [1, 3, 1] {
            copy = copy
                .step(NonZero::new(budget).expect("positive budget"))
                .continue_value()
                .expect("copy budget exhausted");
        }
        copy.step(NonZero::new(2).expect("positive budget"))
            .break_value()
            .expect("complete output")
    });
    assert_eq!(allocs, 0);
    assert_eq!(output.as_slice(), b"abcdef");
}

#[test]
fn insertion_returns_item() {
    let pool = segments::Pool::try_new(segments::Plan {
        segments: 2,
        chains: 0,
    })
    .expect("pool allocation");
    let mut chain = pool.try_chain().expect("metadata edge");
    chain
        .try_insert(try_item(b"first").expect("nonempty fixture owner"))
        .as_ref()
        .expect("metadata admits the retained item");
    let second = storage::Shared::try_copy(b"second").expect("fixture owner");
    let pointer = second.as_ptr();
    let (result, activity) = Tracker::measure(|| chain.try_push(second));
    assert_eq!(activity, [0; 4]);

    let error = result.expect_err("descriptor rejection");
    let (second, error) = error.into_parts();
    assert!(
        error
            == segments::Error::ChainCapacity(capacity::Shortage {
                requested: NonZero::<usize>::MIN,
                available: 0,
            })
    );
    assert_eq!(second.as_ptr(), pointer);
    assert_eq!(chain.contiguous(), Some(b"first".as_slice()));
    assert!(chain.count() == segments::Count::ONE);
    assert_eq!(pool.available().segments, 1);
}

#[test]
fn extension_returns_many() {
    for plan in [
        segments::Plan {
            segments: 1,
            chains: 0,
        },
        segments::Plan {
            segments: 2,
            chains: 0,
        },
    ] {
        let origin = segments::Pool::try_new(segments::Plan {
            segments: 2,
            chains: 1,
        })
        .expect("source pool allocation");
        let source = try_many(&origin).expect("two-owner fixture");
        let pointer = source.front().as_slice().as_ptr();
        let pool = segments::Pool::try_new(plan).expect("target pool allocation");
        let mut target = pool.try_chain().expect("target edge");
        let (result, activity) = Tracker::measure(|| target.try_extend(source));
        assert_eq!(activity, [0; 4]);

        let error = result.expect_err("target capacity rejection");
        let (source, error) = error.into_parts();
        match plan.segments {
            1 => assert!(
                error
                    == segments::Error::SegmentCapacity(capacity::Shortage {
                        requested: NonZero::new(2).expect("positive request"),
                        available: 1,
                    })
            ),
            _ => assert!(
                error
                    == segments::Error::ChainCapacity(capacity::Shortage {
                        requested: NonZero::<usize>::MIN,
                        available: 0,
                    })
            ),
        }
        assert!(source.as_chain().count() == segments::Count::TWO);
        assert_eq!(source.front().as_slice().as_ptr(), pointer);
        assert!(
            source
                .as_chain()
                .segments()
                .map(|owner| owner.as_slice())
                .eq([b"first".as_slice(), b"second"])
        );
        assert!(target.is_empty());
        assert_eq!(origin.available().segments, 0);
        assert_eq!(origin.available().chains, 0);
        assert_eq!(pool.available().segments, plan.segments);
        assert_eq!(pool.available().chains, plan.chains);
    }
}

#[test]
fn extension_reuses_nodes() {
    for (shared, recycled) in [(true, 0), (false, 0), (false, 1), (false, 2), (false, 3)] {
        let origin = segments::Pool::try_new(segments::Plan {
            segments: 3,
            chains: 1,
        })
        .expect("source pool allocation");
        let pool = segments::Pool::try_new(segments::Plan {
            segments: 3.max(1 + recycled),
            chains: 1,
        })
        .expect("target pool allocation");
        let source = try_many(&origin).expect("two-owner fixture");
        let pointers: [_; 2] = array::from_fn(|index| {
            source
                .as_chain()
                .segments()
                .nth(index)
                .expect("source owner")
                .as_slice()
                .as_ptr()
        });
        let pool = if shared { &origin } else { &pool };
        let mut target = pool.try_chain().expect("target edge");
        target
            .try_insert(try_item(b"prefix").expect("nonempty fixture owner"))
            .as_ref()
            .expect("metadata admits the retained item");
        let mut spare = pool.try_chain().expect("spare chain");
        for _ in 0..recycled {
            spare
                .try_insert(try_item(b"r").expect("recyclable owner"))
                .expect("spare slot");
        }
        drop(spare);
        let mut returned = origin.try_chain().expect("source free list");
        if recycled == 3 {
            returned
                .try_insert(try_item(b"old").expect("source owner"))
                .expect("third slot");
            returned.clear();
        }
        let (result, activity) = Tracker::measure(|| target.try_extend(source));
        result.as_ref().expect("required fixture outcome");
        assert_eq!(activity, [0; 4]);
        assert!(
            target
                .segments()
                .skip(1)
                .zip(pointers)
                .all(|(owner, pointer)| owner.as_slice().as_ptr() == pointer)
        );
        let ((), activity) = Tracker::measure(|| {
            let front = target.front_entry().expect("pooled front").take();
            target
                .try_insert(front)
                .as_ref()
                .expect("metadata admits the retained item");
        });
        assert_eq!(activity, [0; 4]);
        assert!(target.count() == segments::Count::new(3));
        assert!(target.segments().map(|owner| owner.as_slice()).eq([
            b"first".as_slice(),
            b"second",
            b"prefix"
        ]));
        assert_eq!(pool.available().segments, pool.capacity().segments - 3);
        if recycled == 3 {
            target
                .try_insert(try_item(b"suffix").expect("last owner"))
                .expect("remaining free slot");
            assert_eq!(
                target.segments().last().expect("last segment").as_slice(),
                b"suffix"
            );
            for _ in 0..origin.capacity().segments {
                returned
                    .try_insert(try_item(b"r").expect("new source owner"))
                    .expect("returned source slot");
            }
            assert_eq!(returned.count(), segments::Count::new(3));
        }
    }
}

#[test]
fn join_returns_owners() {
    let first = segments::Pool::try_new(segments::Plan {
        segments: 2,
        chains: 1,
    })
    .expect("left pool allocation");
    let second = segments::Pool::try_new(segments::Plan {
        segments: 2,
        chains: 1,
    })
    .expect("right pool allocation");
    let left = try_many(&first).expect("two-owner fixture");
    let right = try_many(&second).expect("two-owner fixture");
    let pointers = [
        left.front().as_slice().as_ptr(),
        right.front().as_slice().as_ptr(),
    ];
    let (result, activity) =
        Tracker::measure(|| Tracker::fail_after(0, || segments::Many::try_from((left, right))));
    assert_eq!(activity, [0; 4]);

    let error = result.expect_err("exact metadata rejection");
    let ((left, right), error) = error.into_parts();
    assert!(
        matches!(error, segments::assembly::Error::Nodes { shortage, .. }
        if shortage.requested.get() == 2 && shortage.available == 0)
    );
    for (source, pointer) in [left, right].iter().zip(pointers) {
        assert!(source.as_chain().count() == segments::Count::TWO);
        assert_eq!(source.front().as_slice().as_ptr(), pointer);
    }
}

#[test]
fn discard_preserves_pooled_nodes_and_charges() {
    use buffer::{Residency, hold::Charge};

    for discard_middle in [false, true] {
        let pool = segments::Pool::try_new(segments::Plan {
            segments: 3,
            chains: 1,
        })
        .expect("metadata pool");
        let first = storage::Shared::try_copy(b"first").expect("first owner");
        let last = storage::Shared::try_copy(b"last").expect("last owner");
        let first_resident = first.resident();
        let expected = Charge::from_owner(last.len(), last.resident());
        let payload = last.as_slice().as_ptr();
        let mut chain = pool.try_chain().expect("metadata edge");
        for owner in [
            resident::Shared::from(first),
            resident::Shared::from(b"middle".as_slice()),
            resident::Shared::from(last),
        ] {
            assert!(chain.try_push(owner).is_ok());
        }
        let segments::Shape::Many(source) = chain.into_shape() else {
            panic!("three owners")
        };
        let last_slot = ptr::from_ref(source.as_chain().segments().last().expect("last node"));
        let mut source = segments::Pooled::from(source);
        assert!(source.discard_before(4).is_none());
        let ((len, resident), activity) =
            Tracker::counts(|| source.discard_before(6).expect("covered first owner"));
        assert_eq!((len.get(), resident, activity), (5, first_resident, [0, 1]));
        let segments::Members::Many(pair) = source.members() else {
            panic!("two owners")
        };
        assert_eq!(pair.len().get(), b"middlelast".len());
        assert_eq!(pair.as_chain().count(), segments::Count::TWO);
        assert_eq!(pair.front().as_slice(), b"middle");
        assert_eq!(Charge::from(pair.as_chain()), expected);
        let available = pool.available();
        assert_eq!((available.segments, available.chains), (1, 0));

        if discard_middle {
            let ((len, resident), activity) =
                Tracker::counts(|| source.discard_before(6).expect("covered borrowed owner"));
            assert_eq!((len.get(), resident, activity), (6, 0, [0, 0]));
            let segments::Members::One(last) = source.members() else {
                panic!("one owner")
            };
            assert_eq!(ptr::from_ref(last.get_ref()), last_slot);
            assert_eq!(last.as_ptr(), payload);
            let available = pool.available();
            assert_eq!((available.segments, available.chains), (2, 1));
            assert!(source.discard_before(usize::MAX).is_none());
        }
        assert_eq!(Tracker::counts(|| Charge::from(source)), (expected, [0, 1]));
        assert!(pool.is_idle());
    }
}

#[test]
fn transfers_complete_front() {
    let first = *b"head";
    let last = *b"tail";
    let pool = (segments::Pool::<resident::Shared<'_>>::try_new(segments::Plan {
        segments: 2,
        chains: 1,
    }))
    .expect("the two-segment pool must allocate");
    let mut owners = (pool.try_chain()).expect("fresh pool must admit a chain owner");
    assert!(
        owners
            .try_push(resident::Shared::from(first.as_slice()))
            .is_ok()
    );
    assert!(
        owners
            .try_push(resident::Shared::from(last.as_slice()))
            .is_ok()
    );

    let segments::Shape::Many(owners) = owners.into_shape() else {
        panic!("two owners");
    };
    let chunk = segments::Nonempty::Many(owners);
    assert!(!chunk.is_single());
    let pointer = chunk.front().as_slice().as_ptr();
    let (result, count) = Tracker::count(|| chunk.try_pop(usize::MAX));
    let (head, rest) = result
        .map_err(|(error, _)| error)
        .expect("a complete front must move without retaining");
    assert_eq!(count, 0);
    assert_eq!(head.as_slice(), first);
    assert_eq!(head.as_slice().as_ptr(), pointer);
    assert_eq!(rest.contiguous(), Some(last.as_slice()));
    assert_eq!(rest.segments().len(), 1);
    assert_eq!(rest.len(), last.len());
    assert!(pool.is_idle());
}

#[test]
fn preserves_partial_front() {
    let mut first = Vec::with_capacity(32);
    first.extend_from_slice(b"head");
    let pointer = first.as_ptr();
    let first = (storage::Shared::try_from(&mut first)).expect("the vector owner must allocate");
    let last = *b"tail";
    let pool = (segments::Pool::<resident::Shared<'_>>::try_new(segments::Plan {
        segments: 2,
        chains: 1,
    }))
    .expect("the two-segment pool must allocate");
    let mut owners = (pool.try_chain()).expect("fresh pool must admit a chain owner");
    assert!(owners.try_push(resident::Shared::from(first)).is_ok());
    assert!(
        owners
            .try_push(resident::Shared::from(last.as_slice()))
            .is_ok()
    );

    let segments::Shape::Many(owners) = owners.into_shape() else {
        panic!("two owners");
    };
    let chunk = segments::Nonempty::Many(owners);
    let (result, activity) = Tracker::measure(|| chunk.try_pop(2));
    let (head, rest) = result
        .map_err(|(error, _)| error)
        .expect("the partial front must preserve its original chain");
    assert_eq!(activity, [0; 4]);
    assert_eq!(rest.len(), 6);
    assert_eq!(rest.segments().len(), 2);
    let mut segments = rest.segments();
    let first = (segments.next()).expect("the remaining front must be present");
    assert_eq!(first, b"ad");
    assert_eq!(first.as_ptr(), pointer.wrapping_add(2));
    assert_eq!(segments.next(), Some(last.as_slice()));
    assert_eq!(segments.next(), None);
    drop(segments);
    let ((), activity) = Tracker::measure(|| drop(rest));
    assert_eq!(activity, [0; 4]);
    assert!(pool.is_idle());
    assert_eq!(head.as_slice(), b"he");
    assert_eq!(head.as_slice().as_ptr(), pointer);
    let ((), freed) = Tracker::measure(|| drop(head));
    assert_eq!(freed[..3], [0, 0, 2]);
}

#[test]
fn preserves_remainder() {
    let data = *b"head";
    for limit in [0, 2, data.len(), usize::MAX] {
        let chunk = segments::Nonempty::One(storage::NonEmpty::from(&data));
        let (result, activity) = Tracker::measure(|| chunk.try_pop(limit));
        let (head, rest) = result
            .map_err(|(error, _)| error)
            .expect("a borrowed prefix needs no retention capacity");
        assert_eq!(activity, [0; 4]);
        let split = limit.min(data.len());
        assert_eq!(head.as_slice(), &data[..split]);
        if split != 0 {
            assert_eq!(head.as_slice().as_ptr(), data.as_ptr());
        }
        assert_eq!(rest.contiguous(), Some(&data[split..]));
        assert_eq!(rest.segments().len(), usize::from(split < data.len()));
        assert_eq!(rest.is_empty(), split == data.len());
        if split < data.len() {
            let segments::Shape::One(rest) = rest else {
                panic!("single suffix");
            };
            assert_eq!(rest.as_ptr(), data[split..].as_ptr());
        }
    }
}
