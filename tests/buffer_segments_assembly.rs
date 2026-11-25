pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::num::NonZero;

use common::{
    alloc::system::Tracker,
    buffer::{try_fill, try_item, try_many},
};
use o3::{
    alloc,
    buffer::{
        Residency as _,
        raw::{Slice, Store},
        resident,
        segments::{self, Drain, Shape, assembly, queue},
        storage,
        write::consume::Consume as _,
    },
    depot::capacity::{self, Count},
};

#[test]
fn initial_allocation_preserves_both_owners() {
    let first = try_item(b"left").expect("first owner");
    let last = try_item(b"right").expect("last owner");
    let pointers = [first.as_ptr(), last.as_ptr()];
    let mut target = Shape::<resident::Shared<'_>>::Empty;
    Tracker::fail_after(0, || target.try_insert(first.into())).expect("inline first owner");
    let rejected =
        Tracker::fail_after(0, || target.try_insert(last.into())).expect_err("metadata allocation");
    let (incoming, error) = rejected.into_parts();
    assert_eq!(error, assembly::Error::Metadata(alloc::Error::Exhausted));
    assert_eq!(
        target.contiguous().expect("original target").as_ptr(),
        pointers[0]
    );
    assert_eq!(incoming.as_ptr(), pointers[1]);
    target.try_insert(incoming).expect("original pair");
    assert!(target.segments().map(<[u8]>::as_ptr).eq(pointers));
}

#[test]
fn joins_without_allocation() {
    let pool = segments::Pool::try_new(segments::Plan {
        segments: 4,
        chains: 2,
    })
    .expect("same-pool metadata");
    let left = try_many(&pool).expect("first chain");
    let right = try_many(&pool).expect("second chain");
    let pointers = left
        .as_chain()
        .segments()
        .chain(right.as_chain().segments())
        .map(|owner| owner.as_slice().as_ptr())
        .collect::<Vec<_>>();

    let mut joined = Shape::Empty;
    let (result, allocs) = Tracker::count(|| {
        joined.try_append(Shape::Many(left))?;
        joined.try_append(Shape::Empty)?;
        joined.try_append(Shape::Many(right))
    });
    assert_eq!(allocs, 0);
    result.expect("same-pool join");
    assert!(joined.segments().map(<[u8]>::as_ptr).eq(pointers));
    drop(joined);
    assert!(pool.is_idle());
}

#[test]
fn keeps_insert_cause() {
    for front in [false, true] {
        let pool = segments::Pool::try_new(segments::Plan {
            segments: 2,
            chains: 1,
        })
        .expect("metadata fixture");
        let chain = try_many(&pool).expect("full chain");
        let item = try_item(b"last").expect("incoming owner");
        let pointers = chain
            .as_chain()
            .segments()
            .map(|owner| owner.as_slice().as_ptr())
            .chain([item.as_ptr()])
            .collect::<Vec<_>>();
        let before = pool.available();
        let (mut target, input) = if front {
            (Shape::One(item), Shape::Many(chain))
        } else {
            (Shape::Many(chain), Shape::One(item))
        };
        let (result, hot) =
            Tracker::measure(|| Tracker::fail_after(0, || target.try_append(input)));
        assert_eq!(hot, [0; 4]);
        let rejected = result.expect_err("fresh metadata allocation must fail");
        let (input, error) = rejected.into_parts();
        assert_eq!(
            error,
            assembly::Error::Nodes {
                shortage: capacity::Shortage {
                    requested: NonZero::<usize>::MIN,
                    available: 0,
                },
                allocation: alloc::Error::Exhausted,
            }
        );
        assert_eq!(pool.available().segments, before.segments);
        assert_eq!(pool.available().chains, before.chains);
        let (chain, item) = if front {
            (&input, &target)
        } else {
            (&target, &input)
        };
        assert!(chain.segments().eq([b"first".as_slice(), b"second"]));
        assert_eq!(item.contiguous(), Some(b"last".as_slice()));
        let (result, allocs) = Tracker::count(|| target.try_append(input));
        result.expect("fallback assembly");
        assert_eq!(allocs, 1);
        let order = if front { [2, 0, 1] } else { [0, 1, 2] };
        assert!(
            target
                .segments()
                .map(<[u8]>::as_ptr)
                .eq(order.map(|index| pointers[index]))
        );
        assert!(pool.is_idle());
    }
}

#[test]
fn inserts_without_alloc() {
    let pool = segments::Pool::try_new(segments::Plan {
        segments: 3,
        chains: 1,
    })
    .expect("local assembly pool");
    let mut target = Shape::Many(try_many(&pool).expect("retained chain"));
    let item = try_item(b"last").expect("incoming owner");
    let (local, hot) = Tracker::measure(|| target.try_insert(item));
    local.expect("available metadata admits locally");
    assert_eq!(hot, [0; 4]);
}

#[test]
fn joins_distinct_pools() {
    let values: [&[u8]; 4] = [b"ab", b"cde", b"fghi", b"jk"];
    for (counts, room, destination) in [
        ([2, 3], [1, 0], None),
        ([3, 2], [0, 1], None),
        ([2, 3], [3, 0], Some(0)),
        ([2, 4], [0, 2], Some(1)),
        ([2, 4], [4, 2], Some(1)),
        ([3, 2], [2, 3], Some(0)),
        ([3, 2], [0, 3], Some(1)),
        ([2, 2], [2, 2], Some(0)),
    ] {
        let pools = [0, 1].map(|i| {
            segments::Pool::try_new(segments::Plan {
                segments: counts[i] + room[i],
                chains: 1,
            })
            .expect("pool allocation")
        });
        let [mut target, mut source] = [0, 1].map(|i| {
            let mut chain = pools[i].try_chain().expect("chain edge");
            chain
                .try_insert(try_item(values[0]).expect("owned head").into())
                .expect("head slot");
            try_fill(&mut chain, &values[1..counts[i]]).expect("borrowed suffix");
            chain.into_shape()
        });
        let range = |owner: &o3::buffer::resident::Shared<'_>| owner.as_slice().as_ptr_range();
        let original = [&target, &source].map(|part| part.owners().map(range).collect::<Vec<_>>());
        let len = target.len() + source.len();
        let resident = target
            .owners()
            .chain(source.owners())
            .map(|owner| owner.resident())
            .sum();
        if destination.is_none() {
            let (result, activity) =
                Tracker::measure(|| Tracker::fail_after(0, || target.try_append(source)));
            assert_eq!(activity, [0; 4]);
            let (incoming, error) = result.expect_err("fresh pool allocation").into_parts();
            source = incoming;
            assert_eq!(
                error,
                assembly::Error::Nodes {
                    shortage: capacity::Shortage {
                        requested: NonZero::new(counts[1]).expect("source nodes"),
                        available: room[0]
                    },
                    allocation: alloc::Error::Exhausted,
                }
            );
            assert_eq!(pools.each_ref().map(|pool| pool.available().segments), room);
            for (part, spans) in [&target, &source].into_iter().zip(&original) {
                assert!(part.owners().map(range).eq(spans.iter().cloned()));
            }
        }
        let (joined, activity) = Tracker::measure(|| target.try_append(source));
        joined.expect("admitted join");
        assert_eq!(activity[0], usize::from(destination.is_none()));
        assert_eq!(activity[2], 0);
        for (i, pool) in pools.iter().enumerate() {
            assert_eq!(pool.is_idle(), Some(i) != destination);
        }
        let Shape::Many(joined) = target else {
            panic!("joined owners")
        };
        let mut joined = segments::Chain::from(joined);
        assert_eq!((joined.len(), joined.resident()), (len, resident));
        for span in original.into_iter().flatten() {
            let owner = joined.front_entry().expect("ordered owner").take();
            assert_eq!(range(owner.get_ref()), span);
        }
        assert!(joined.is_empty());
        assert!(pools.iter().all(segments::Pool::is_idle));
    }
}

#[test]
fn checks_initial_ranges() {
    let created = queue::Fifo::try_with(queue::Capacity::new(Count::new(32), Count::new(3)));
    let mut source = created.expect("queue storage");
    examine(&source, b"");
    for bytes in [b"abc".as_slice(), b"de", b"fghij"] {
        let owner = storage::Shared::try_copy(bytes).expect("segment owner");
        source
            .try_push(owner)
            .as_ref()
            .expect("required fixture outcome");
    }
    examine(&source, b"abcdefghij");
}

#[test]
fn keeps_source_borrow() {
    let created = queue::Fifo::try_with(queue::Capacity::new(Count::new(3), Count::new(1)));
    let mut source = created.expect("queue storage");
    let owner = storage::Shared::try_copy(b"abc").expect("segment owner");
    let address = owner.as_slice().as_ptr();
    source
        .try_push(owner)
        .as_ref()
        .expect("required fixture outcome");
    assert_eq!(first(&source), Ok(Some(b"abc")));
    let result = first(&source);
    assert!(matches!(result, Ok(Some(bytes)) if bytes.as_ptr() == address));
    let mut cursor = source.cursor();
    assert!(cursor.seek(usize::MAX).is_err());
    let selected = queue::Array::<_, 3>::try_new(&cursor, 0).expect("cursor remains at start");
    let mut bytes = [0; 3];
    selected.copy(&mut bytes);
    assert_eq!(bytes, *b"abc");
}

#[test]
fn returns_rejected_owner() {
    let created = queue::Fifo::try_with(queue::Capacity::new(Count::new(8), Count::new(0)));
    let mut source = created.expect("empty queue storage");
    source
        .try_push(storage::Shared::new())
        .as_ref()
        .expect("required fixture outcome");
    let owner = storage::Shared::try_copy(b"abc").expect("rejected owner");
    let address = owner.as_slice().as_ptr();
    let result = source.try_push(owner);
    let rejected = result.expect_err("zero segment capacity");
    let (owner, error) = rejected.into_parts();
    assert_eq!(error, queue::Error::Segments { capacity: 0 });
    assert_eq!(owner.as_slice(), b"abc");
    assert_eq!(owner.as_slice().as_ptr(), address);
    assert_eq!(source.len(), 0);
}

#[test]
fn consumes_admitted_prefix() {
    for amount in 0..=10 {
        let capacity = queue::Capacity::new(Count::new(32), Count::new(3));
        let mut source = queue::Fifo::try_with(capacity).expect("queue storage");
        for bytes in [b"abc".as_slice(), b"de", b"fghij"] {
            let owner = storage::Shared::try_copy(bytes).expect("initial owner");
            source
                .try_push(owner)
                .as_ref()
                .expect("required fixture outcome");
        }
        source.try_consume(3).expect("release front slot");
        let owner = storage::Shared::try_copy(b"klm").expect("wrapped owner");
        source
            .try_push(owner)
            .as_ref()
            .expect("required fixture outcome");
        let result = Drain::try_new(&mut source, 11);
        let rejected = result.err().expect("oversized prefix");
        let (required, room) = rejected.into_parts();
        assert_eq!((required.get(), room), (11, 10));
        {
            let pending = Drain::try_new(&mut source, amount).expect("bounded prefix");
            assert_eq!(pending.as_ref().len(), 10);
        }
        examine(&source, b"defghijklm");

        let pending = Drain::try_new(&mut source, amount).expect("unchanged admission");
        let ((), activity) = Tracker::measure(|| pending.commit());
        assert_eq!(activity[0], 0);
        assert_eq!(activity[1], 0);
        let released = [2, 7, 10].into_iter().filter(|&end| end <= amount).count();
        assert_eq!(activity[2], released);
        assert_eq!(source.segments(), 3 - released);
        examine(&source, &b"defghijklm"[amount..]);
        source.try_consume(10 - amount).expect("remaining suffix");
        assert_eq!(source.segments(), 0);
        let owner = storage::Shared::try_copy(b"next").expect("reused owner");
        source
            .try_push(owner)
            .as_ref()
            .expect("required fixture outcome");
        examine(&source, b"next");
    }
}

fn check<const N: usize>(source: &queue::Fifo<storage::Shared>, expected: &[u8]) {
    for offset in 0..=expected.len() + 1 {
        let selected = queue::Array::<_, N>::try_new(&source.cursor(), offset);
        match selected {
            Ok(mut selected) => {
                assert!(offset + N <= expected.len());
                let mut copied = [0; N];
                let ((), activity) = Tracker::measure(|| {
                    if let Some(bytes) = selected.contiguous() {
                        assert_eq!(bytes.as_slice(), &expected[offset..offset + N]);
                    }
                    selected.copy(&mut copied);
                });
                assert_eq!(copied.as_slice(), &expected[offset..offset + N]);
                assert_eq!(activity, [0; 4]);
            }
            Err(bounds) => {
                assert!(offset + N > expected.len());
                assert_eq!(
                    bounds,
                    queue::Bounds {
                        offset,
                        amount: N,
                        floor: 0,
                        ceiling: expected.len(),
                    }
                );
            }
        }
    }
    let overflow = queue::Array::<_, N>::try_new(&source.cursor(), usize::MAX);
    assert!(
        matches!(overflow, Err(queue::Bounds { offset: usize::MAX, amount, floor: 0, ceiling }) if amount == N && ceiling == expected.len())
    );
}

fn examine(source: &queue::Fifo<storage::Shared>, expected: &[u8]) {
    check::<0>(source, expected);
    check::<1>(source, expected);
    check::<3>(source, expected);
    check::<5>(source, expected);
    check::<9>(source, expected);
    check::<24>(source, expected);
}

fn first(source: &queue::Fifo<storage::Shared>) -> Result<Option<&[u8; 3]>, queue::Bounds> {
    queue::Array::try_new(&source.cursor(), 0).map(|mut array| array.contiguous())
}

#[test]
fn preserves_empty_owner() {
    let pool = segments::Pool::try_new(segments::Plan {
        segments: 0,
        chains: 0,
    })
    .expect("empty metadata");
    let mut chain = pool.scoped();
    let mut fifo = queue::Fifo::try_with(queue::Capacity::new(Count::EMPTY, Count::EMPTY))
        .expect("empty queue");
    let mut owner = storage::Shared::try_copy(b"x").expect("retained backing");
    let resident = owner.resident();
    Slice::try_with(&mut owner, 0..0, Store::restrict).expect("retain empty range");
    let pointer = owner.as_slice().as_ptr();
    let (result, counts) = Tracker::counts(|| {
        let owner = chain
            .try_push(owner)
            .expect("empty admission")
            .expect("empty owner contributes no segment");
        assert_eq!(
            (owner.as_slice().as_ptr(), owner.resident()),
            (pointer, resident)
        );
        fifo.try_push(owner)
    });
    result
        .as_ref()
        .expect("empty owner bypasses both zero capacities");
    assert_eq!(counts, [0, 1]);
    assert!(chain.is_empty());
    assert!(fifo.is_empty());
}
