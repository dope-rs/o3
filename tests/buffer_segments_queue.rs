pub mod common;

use common::{
    alloc::system::Tracker,
    buffer::{domain::Capacity, scatter::Scatter},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{mem::MaybeUninit, num::NonZero, ops::Range, ptr};

use o3::buffer::{
    Residency as _, hold, resident,
    segments::{
        self, queue,
        raw::{Data, Header},
    },
    storage::{NonEmpty, Shared, inline},
    write::consume::Consume as _,
};

#[test]
fn uses_cursor_extent() {
    use common::buffer::scatter::Reported;
    use o3::buffer::raw::Chunks as _;

    for len in [0, usize::MAX] {
        let source = Reported(b"abcd", len);
        assert_eq!(source.suffix::<2>(), Some(*b"cd"));
        assert_eq!(source.suffix::<5>(), None);
        assert_eq!(source.cursor(4), Some(b"".as_slice()));
        assert_eq!(source.cursor(5), None);
    }
}

#[test]
fn projects_suffixes() -> Result<(), &'static str> {
    use o3::buffer::raw::Chunks as _;

    let mut queue = Scatter::fifo(9, 3, []).expect("queue");
    let retain = hold::Retention::<Shared<resident::State<'_>>>::default();
    let pool = Scatter::metadata(3, 1).expect("pool");
    let short = Scatter::metadata(1, 0).expect("pool");
    let unbound = hold::CopyError::Authority(resident::BindError::Unbound);
    let denials = [
        (&short, queue::RetainError::Segments(Scatter::ONE_SHORT)),
        (&pool, queue::RetainError::Copy(unbound)),
    ];
    let copy = hold::Policy::new(usize::MAX, 0);
    let empty = queue.prefix(usize::MAX).get(0..0).expect("empty range");
    let held = pool
        .try_bound(&empty, &retain, copy)
        .expect("empty projection needs no copy authority");
    assert_eq!(held.count(), segments::Count::EMPTY);
    assert!(held.is_empty());

    for bytes in [b"abc", b"def", b"ghi"] {
        queue
            .try_push(Shared::try_copy(bytes).expect("owned segment").into())
            .as_ref()
            .expect("source owner");
    }
    for (wrapped, bytes) in [(false, b"abcdefghi"), (true, b"defghijkl")] {
        if wrapped {
            queue.try_consume(3).expect("release first slot");
            queue
                .try_push(Shared::try_copy(b"jkl").expect("owned segment").into())
                .as_ref()
                .expect("reuse wrapped slot");
        }
        let whole = queue.prefix(usize::MAX);
        let suffix = whole.get(4..9).expect("middle-owner suffix");
        assert!(queue.chunks().flatten().eq(bytes));
        assert!(suffix.cursor(1).ok_or("offset")?.flatten().eq(&bytes[5..]));
        assert!(suffix.cursor(5).ok_or("end")?.next().is_none());
        assert!(suffix.cursor(6).is_none());
        assert_eq!(suffix.suffix::<4>().ok_or("short suffix")?, bytes[5..]);
        assert_eq!(suffix.suffix::<6>(), None);
        assert_eq!(suffix.suffix::<0>(), Some([]));
        for (metadata, expected) in denials {
            assert_eq!(
                metadata.try_bound(&suffix, &retain, copy).err(),
                Some(expected)
            );
            assert!(metadata.available() == metadata.capacity());
        }

        for (range, count) in [(0..9, 3), (3..9, 2), (4..9, 2), (4..8, 2), (9..9, 0)] {
            let slice = whole.get(range.clone()).expect("suffix range");
            let mut held = pool
                .try_bound(&slice, &retain, hold::Policy::new(0, usize::MAX))
                .expect("metadata and source remain reusable");
            assert_eq!(held.count().into_raw(), count);
            let input = &bytes[range];
            assert!(held.chunks().flatten().eq(input));

            let mut output = inline::Bytes::<7>::new();
            let start = if wrapped { 3 } else { 0 };
            output.fit(start).commit();
            held.copy_prefix(&mut output);
            let (prefix, suffix) = input.split_at((7 - start).min(input.len()));
            assert_eq!(&output.as_ref()[start..], prefix);
            assert!(held.chunks().flatten().eq(suffix));
            let count = suffix.len().div_ceil(3);
            let free = pool.available();
            assert_eq!(held.count().into_raw() as usize, count);
            assert_eq!(
                (free.segments, free.chains),
                (3 - count, usize::from(count < 2))
            );
            let rest = held.take();
            assert_eq!(rest.as_ref().map_or(0, |data| data.resident()), 3 * count);
            if let Some(data) = rest {
                use o3::mem::slot::Vacant;

                let expected = hold::Charge::from_commit(suffix.len(), 3 * count, count);
                assert_eq!(*data.write_charge(&mut MaybeUninit::uninit()), expected);
                let mut total = hold::Charge::default();
                let mut place = MaybeUninit::uninit();
                unsafe { Data::release(Vacant::new(&mut place).insert(data), &mut total) };
                assert_eq!(total, expected);
            }
            assert!(pool.available() == pool.capacity());
        }
    }
    Ok(())
}

#[test]
fn projects_mixed_owners() {
    use o3::mem::slot::Vacant;

    let [first, large, c, d] = Scatter::copied([b"ab", &[b'x'; 64], b"c", b"d"]).expect("owners");
    let first_at = first.as_ref().as_ptr();
    let large_at = large.as_ref().as_ptr();
    let queue = Scatter::fifo(68, 4, [first, c, d, large]).expect("queue");
    let pool = Scatter::metadata(4, 1).expect("pool");
    let retain = hold::Retention::<Shared>::default();
    let slice = queue.prefix(usize::MAX).get(0..6).expect("mixed range");
    let mut held = pool
        .try_bound(&slice, &retain, hold::Policy::new(1, 2))
        .expect("share small owner and copy large projection");
    assert!(held.chunks().flatten().eq(b"abcdxx"));
    {
        let mut chunks = held.chunks();
        assert_eq!(chunks.next().expect("shared bytes").as_ptr(), first_at);
        assert_ne!(chunks.last().expect("copied bytes").as_ptr(), large_at);
    }
    let mut source = held.take().expect("nonempty projection").into_inline();
    assert_eq!(source.resident(), 6);
    let mut offset = 1;
    let mut charge = hold::Charge::default();
    let released = unsafe { Data::pop_prefix(&mut source, &mut offset, [&mut charge]) };
    assert_eq!(
        (released, offset, charge),
        ((0, 0), 1, hold::Charge::default())
    );
    assert_eq!(source.front().as_ref().as_ptr(), first_at);
    offset = 3;
    // SAFETY: ab and c exactly fill the admitted prefix of abcdxx.
    let released = unsafe { Data::pop_prefix(&mut source, &mut offset, [&mut charge]) };
    assert_eq!(
        (released, offset, charge),
        ((3, 2), 0, hold::Charge::from_commit(3, 3, 2))
    );
    offset = 2;
    // SAFETY: dx is a strict prefix of the remaining dxx.
    let released = unsafe { Data::pop_prefix(&mut source, &mut offset, []) };
    assert_eq!(
        (released, offset, source.contiguous()),
        ((1, 1), 1, Some(b"xx".as_slice()))
    );
    let mut place = MaybeUninit::uninit();
    unsafe { Data::release(Vacant::new(&mut place).insert(source), &mut charge) };
    assert_eq!(charge, hold::Charge::from_commit(5, 5, 3));
    assert!(pool.available() == pool.capacity());
}

#[test]
fn restores_projection() -> Result<(), &'static str> {
    Capacity(2)
        .try_scope(|budget| {
            let retain = hold::Retention::bound(budget.any());
            let queue = Scatter::fifo(
                76,
                4,
                [
                    b"abcdefgh".as_slice().into(),
                    b"ij".as_slice().into(),
                    b"kl".as_slice().into(),
                    Shared::try_copy(&[b'm'; 64]).expect("owned source").into(),
                ],
            )
            .expect("queue");
            let pool = Scatter::metadata(5, 1).expect("pool");
            let mut sibling = Scatter::lane(&pool, [b"x".as_slice().into()]).expect("sibling");
            let spare = pool.available();
            let slice = queue
                .prefix(usize::MAX)
                .get(0..14)
                .expect("one unread owner after failure");
            let error = pool
                .try_bound(&slice, &retain, hold::Policy::new(8, 2))
                .err()
                .ok_or("second copy exceeds the unchanged budget")?;
            assert!(matches!(
                error,
                queue::RetainError::Copy(hold::CopyError::Resident(
                    resident::AllocError::Budget(cause)
                )) if cause.into_parts().0.get() == 2 && cause.into_parts().1 == 0
            ));
            assert_eq!(budget.resident(), 0);
            assert!(pool.available() == spare);
            let mut bytes = [0; 14];
            queue::Array::try_new(&queue.cursor(), 0)
                .expect("unchanged source range")
                .copy(&mut bytes);
            assert_eq!(&bytes, b"abcdefghijklmm");

            let held = pool
                .try_bound(&slice, &retain, hold::Policy::new(0, usize::MAX))
                .expect("all metadata was returned");
            assert_eq!(held.count().into_raw(), 4);
            let free = pool.available();
            assert_eq!((free.segments, free.chains), (0, 0));
            drop(held);
            assert_eq!(sibling.contiguous(), Some(b"x".as_slice()));
            sibling.clear();
            assert!(pool.available() == pool.capacity());
            Ok(())
        })
        .expect("two copied bytes")
}

#[test]
fn replaces_full_partition() {
    let pool = Scatter::metadata(3, 1).expect("pool");
    let mut body = segments::raw::Lane::new(&pool);
    let mut sibling = segments::raw::Lane::new(&pool);
    sibling
        .try_replace(Some(NonEmpty::from(b"x")))
        .expect("independent slot");
    for bytes in [b"a", b"b"] {
        body.try_push(NonEmpty::from(bytes)).expect("input slot");
    }
    let mut empty = segments::raw::Lane::new(&pool);
    let Err(rejected) = empty.try_replace(Some(NonEmpty::from(b"decoded"))) else {
        panic!("no spare node");
    };
    let (output, error) = rejected.into_parts();
    assert_eq!(error, Scatter::NO_NODE);
    body.try_replace(Some(output)).expect("reuse occupied tail");
    assert_eq!(body.contiguous(), Some(b"decoded".as_slice()));
    let free = pool.available();
    assert_eq!((free.segments, free.chains), (1, 1));
    body.try_replace(None).expect("release the final node");
    assert_eq!(body.count(), segments::Count::EMPTY);
    assert_eq!(sibling.contiguous(), Some(b"x".as_slice()));
    drop(sibling);
    assert!(pool.available() == pool.capacity());
}

#[test]
fn rejects_byte_overflow() -> Result<(), &'static str> {
    let [first, rejected] = Scatter::copied([b"ab", b"c"]).expect("owners");
    let mut queue = Scatter::fifo(2, 1, [first]).expect("queue");
    let address = rejected.as_ref().as_ptr();
    queue
        .try_push(Shared::new())
        .as_ref()
        .expect("empty owner bypasses both exhausted capacities");
    let rejected = queue
        .try_push(rejected)
        .err()
        .ok_or("byte overflow precedes the exhausted segment ring")?;
    let (rejected, error) = rejected.into_parts();
    assert!(
        matches!(error, queue::Error::Bytes { requested, available: 0 } if requested.get() == 1)
    );
    assert_eq!(rejected.as_ref(), b"c");
    assert_eq!(rejected.as_ref().as_ptr(), address);
    assert_eq!(queue.segments(), 1);
    assert_eq!(queue.len(), 2);
    Ok(())
}

#[test]
fn keeps_owner_boundaries() {
    let [first, second] = Scatter::copied([b"first", b"second"]).expect("owners");
    let alloc = first.as_ref().as_ptr();
    let queue = Scatter::fifo(11, 2, [first, second]).expect("queue");

    let whole = queue.prefix(usize::MAX);
    for (range, head, tail) in [
        (1..4, b"irs".as_slice(), None),
        (4..7, b"t", Some(b"se".as_slice())),
    ] {
        let address = alloc.wrapping_add(range.start);
        let mut parts = whole.get(range).expect("range").fragments();
        let first = parts.next().expect("first owner");
        assert_eq!(first, head);
        assert_eq!(first.as_ptr(), address);
        assert!(parts.eq(tail));
    }
}

#[test]
fn reads_cursor_arrays() {
    let first = b"abc";
    let owners = [first.as_slice(), b"def", b"ghi"].map(Shared::<resident::State<'_>>::from);
    let queue = Scatter::fifo(9, 3, owners).expect("queue");

    let cursor = queue.cursor();
    let mut scratch = MaybeUninit::uninit();
    let borrowed = queue::Array::<_, 2>::try_new(&cursor, 1)
        .expect("one owner")
        .read(&mut scratch);
    assert_eq!(borrowed.as_ptr(), first[1..].as_ptr());
    let mut scratch = MaybeUninit::uninit();
    let output = scratch.as_ptr();
    let copied = queue::Array::<_, 4>::try_new(&cursor, 2)
        .expect("two owners")
        .read(&mut scratch);
    assert!(ptr::eq(copied, output));
    assert_eq!(copied, b"cdef");

    let rejected = queue::Array::<_, 1>::try_new(&cursor, 9);
    let bounds = rejected.err().expect("assertion failed: rejected.is_err()");
    assert_eq!(bounds.offset, 9);
    assert_eq!(bounds.amount, 1);
    assert_eq!(bounds.floor, 0);
    assert_eq!(bounds.ceiling, 9);

    let mut parts = queue
        .prefix(4)
        .get(2..4)
        .expect("bounded suffix")
        .fragments();
    let Err(bounds) = parts.try_read::<3>(&mut MaybeUninit::uninit()) else {
        unreachable!("bounds")
    };
    assert_eq!((bounds.offset, bounds.ceiling), (2, 4));
    assert_eq!(parts.try_read(&mut MaybeUninit::uninit()), Ok(b"cd"));

    assert_eq!(
        queue::Array::<_, 0>::try_new(&cursor, 9)
            .expect("empty suffix")
            .read(&mut MaybeUninit::uninit()),
        b""
    );
}

#[test]
fn commits_bounded_prefix() {
    for amount in 0..=9 {
        let (prefix, suffix) = b"abcdefghi".split_at(amount);
        let owners = Scatter::copied([b"ab", b"cde", b"fghi"]).expect("owners");
        let mut source = Scatter::fifo(9, 3, owners).expect("queue");
        Capacity(9).rejects(queue::Drain::try_new(&mut source, 10), 10);
        drop(queue::Drain::try_new(&mut source, amount).expect("admission"));
        assert_eq!(source.len(), 9);
        let drain = queue::Drain::try_new(&mut source, amount).expect("retry");
        assert!(drain.fragments().flatten().eq(prefix));
        let ((), [allocs, bytes, frees, _]) = Tracker::measure(|| drain.commit());
        assert_eq!((allocs, bytes), (0, 0));
        assert_eq!(
            frees,
            [2, 5, 9].into_iter().filter(|&end| end <= amount).count()
        );
        let rest = source.prefix(usize::MAX);
        assert!(rest.fragments().flatten().eq(suffix));
        let result = queue::Array::<_, 1>::try_new(&source.cursor(), usize::MAX);
        assert!(
            matches!(result, Err(queue::Bounds { offset: usize::MAX, amount: 1, floor: 0, ceiling }) if ceiling == suffix.len())
        );
        source.try_consume(suffix.len()).expect("remaining prefix");
        source
            .try_push(Shared::try_copy(b"next").expect("next"))
            .expect("reused slot");
        let mut bytes = [0; 4];
        queue::Array::try_new(&source.cursor(), 0)
            .expect("reused range")
            .copy(&mut bytes);
        assert_eq!(bytes, *b"next");
    }
}

#[test]
fn releases_queue_edges() {
    let mut fifo = Scatter::fifo(8, 2, []).expect("queue");
    assert!(fifo.prefix(usize::MAX).is_empty());
    let inputs = [b"abc".as_slice(), b"def", b"gh"];
    let owners = Scatter::copied(inputs).expect("owners");
    let [first, second, third] = &owners;
    let measure = Tracker::begin();
    for owner in [first, second] {
        fifo.try_push(owner.try_clone().expect("alias"))
            .expect("slot");
    }
    let (rejected, error) = fifo
        .try_push(third.try_clone().expect("third alias"))
        .err()
        .expect("the segment ring is full")
        .into_parts();
    assert_eq!(error, queue::Error::Segments { capacity: 2 });
    assert_eq!(rejected.as_ref().as_ptr(), third.as_ref().as_ptr());
    fifo.try_consume(4).expect("prefix");
    fifo.try_push(rejected).expect("reused slot");
    assert!(fifo.prefix(3).fragments().flatten().eq(b"efg"));
    assert!(fifo.prefix(usize::MAX).fragments().flatten().eq(b"efgh"));
    let mut output = [0; 4];
    queue::Array::try_new(&fifo.cursor(), 0)
        .expect("range")
        .copy(&mut output);
    assert_eq!(output, *b"efgh");
    assert_eq!((fifo.segments(), fifo.spare_len()), (2, 4));
    let activity = measure.finish();
    assert_eq!(activity.allocations, 0);
    assert_eq!(activity.deallocations, 0);
    assert_eq!(Tracker::counts(|| drop(fifo)).1, [0, 1]);
    assert!(owners.iter().map(AsRef::as_ref).eq(inputs));
}

#[test]
fn pops_head() {
    let pool = Scatter::metadata(3, 1).expect("pool");
    let [first, last] = Scatter::copied([b"abc", b"ef"]).expect("owners");
    let mut lane =
        Scatter::lane(&pool, [first.into(), b"d".as_slice().into(), last.into()]).expect("lane");
    assert_eq!(lane.pop().expect("head").as_ref(), b"abc");
    assert_eq!((lane.count().into_raw(), lane.len()), (2, 3));
    let free = pool.available();
    assert_eq!((free.segments, free.chains), (1, 0));
    let data = lane.try_take(0..3).expect("range").expect("suffix");
    assert!((&data).into_iter().flatten().eq(b"def"));
    assert_eq!(data.resident(), 2);
    drop(data);
    assert!(pool.available() == pool.capacity());
}

#[test]
fn retire_fit() {
    let pool = Scatter::metadata(2, 1).expect("pool");
    for parts in [&[b"abcd".as_slice()][..], &[b"ab".as_slice(), b"cd"]] {
        let owners = parts
            .iter()
            .copied()
            .map(Shared::<resident::State<'_>>::from);
        let mut lane = Scatter::lane(&pool, owners).expect("lane");
        let free = pool.available();
        Capacity(4).rejects(lane.try_consume(5), 5);
        assert!(lane.chunks().flatten().eq(b"abcd"));
        assert!(pool.available() == free);
        lane.try_consume(4).expect("exact skip");
        assert!(lane.is_empty());
        assert!(pool.available() == pool.capacity());

        for (room, expected) in [(4, b"#abcd"), (1, b"#fula"), (2, b"#fuab"), (3, b"#fabc")] {
            let mut source = Scatter::held(&pool, parts).expect("projection");
            let mut output = inline::Bytes::<5>::from_slice(b"#full").expect("full");
            if room == 4 {
                source.copy_prefix(&mut output);
                assert_eq!(output.as_ref(), b"#full");
                assert!(source.chunks().flatten().eq(b"abcd"));
                assert!(pool.available() == free);
            }
            output.truncate(5 - room);
            source.copy_prefix(&mut output);
            assert_eq!(output.as_ref(), expected);
            assert!(source.chunks().flatten().eq(&b"abcd"[room..]));
            let live = usize::from(room < 4) + usize::from(parts.len() == 2 && room < 2);
            assert_eq!(source.count().into_raw() as usize, live);
            let avail = pool.available();
            assert_eq!(
                (avail.segments, avail.chains),
                (2 - live, usize::from(live < 2))
            );
            drop(source);
            assert!(pool.available() == pool.capacity());
        }
    }
}

#[test]
fn retires() {
    let pool = Scatter::metadata(4, 1).expect("pool");
    for amount in [5, 6] {
        let (prefix, suffix) = b"abcdefghi".split_at(amount);
        for copy in [false, true] {
            let owners = Scatter::copied([b"ab", b"cde", b"fg", b"hi"]).expect("owners");
            let data = if copy {
                let queue = Scatter::fifo(9, 4, owners).expect("queue");
                let mut source = pool
                    .try_bound(
                        &queue.prefix(usize::MAX),
                        &hold::Retention::<Shared>::default(),
                        hold::Policy::new(0, usize::MAX),
                    )
                    .expect("projection");
                drop(queue);
                let mut output = inline::Bytes::<6>::new();
                output.fit(6 - amount).commit();
                source.copy_prefix(&mut output);
                assert_eq!(&output.as_ref()[6 - amount..], prefix);
                source.take().expect("suffix").into_inline()
            } else {
                let mut lane =
                    Scatter::lane(&pool, owners.into_iter().map(Into::into)).expect("lane");
                lane.try_consume(amount).expect("skip");
                lane.try_take(0..suffix.len())
                    .expect("range")
                    .expect("suffix")
            };
            let free = pool.available();
            assert_eq!((free.segments, free.chains), (2, 0));
            assert_eq!(
                (data.len().get(), data.count().get(), data.resident()),
                (suffix.len(), 2, 4)
            );
            assert!((&data).into_iter().flatten().eq(suffix));
            assert_eq!(
                *data.write_charge(&mut MaybeUninit::uninit()),
                hold::Charge::from_commit(suffix.len(), 4, 2)
            );
            drop(data);
            assert!(pool.available() == pool.capacity());
        }
    }
}

#[test]
fn joins_same_pool() {
    use segments::raw::JoinError;

    let parts: [&[u8]; 3] = [b"ab", b"c", b"d"];
    for (segments, chains, cut) in [(4, 2, 2), (3, 1, 1)] {
        let pool = Scatter::metadata(segments, chains).expect("pool");
        let mut left = Scatter::held(&pool, &parts[..cut]).expect("projection");
        let mut right = Scatter::held(&pool, &parts[cut..]).expect("projection");
        let free = pool.available();
        assert_eq!((free.segments, free.chains), (segments - 3, chains - 1));
        let mut empty = segments::raw::Retained::new();
        left.try_join(&mut empty).expect("empty source");
        left.try_join(&mut right).expect("same pool");
        assert!(right.is_empty());
        drop(right);
        assert!(pool.available() == free);
        assert_eq!((left.len(), left.count().into_raw()), (4, 3));
        assert!(left.chunks().flatten().eq(b"abcd"));
        empty.try_join(&mut left).expect("empty target");
        assert!(left.is_empty());
        assert!(empty.chunks().flatten().eq(b"abcd"));
        drop(empty);
        assert!(pool.available() == pool.capacity());
    }

    let pool = Scatter::metadata(4, 1).expect("pool");
    let foreign = Header::try_new(pool.capacity()).expect("foreign");
    let mut other = Scatter::held(&foreign, &[b"z"]).expect("projection");
    let mut left = Scatter::held(&pool, &[b"ab"]).expect("projection");
    let free = pool.available();
    assert_eq!(left.try_join(&mut other), Err(JoinError::Foreign));
    assert!(left.chunks().flatten().eq(b"ab"));
    assert!(other.chunks().flatten().eq(b"z"));
    assert!(pool.available() == free && foreign.available() == free);
    drop(other);
    assert!(foreign.available() == foreign.capacity());

    let blocker = Scatter::held(&pool, &[b"x", b"y"]).expect("projection");
    let mut right = Scatter::held(&pool, &[b"cd"]).expect("projection");
    assert_eq!(
        left.try_join(&mut right),
        Err(JoinError::Segments(Scatter::NO_CHAIN))
    );
    let free = pool.available();
    assert_eq!((free.segments, free.chains), (0, 0));
    assert!(left.chunks().flatten().eq(b"ab"));
    assert!(right.chunks().flatten().eq(b"cd"));
    drop(blocker);
    left.try_join(&mut right).expect("retry");
    assert!(right.is_empty());
    drop(right);
    let joined = left.take().expect("joined");
    assert!((&joined).into_iter().flatten().eq(b"abcd"));
    drop(joined);
    assert!(pool.available() == pool.capacity());
}

#[test]
fn moves_into_empty() {
    let origin = Scatter::metadata(3, 1).expect("origin");
    let target = segments::raw::Inbox::try_new(origin.capacity()).expect("target");
    for (parts, bytes, rest) in [
        (&[b"ab".as_slice(), b"cd"][..], b"abcd".as_slice(), 1),
        (&[b"a".as_slice(), b"b", b"c"], b"abc", 3),
    ] {
        let mut source = Scatter::held(&origin, parts).expect("projection");
        let mut output = segments::raw::Retained::new();
        if parts.len() == 2 {
            let mut lanes = [
                target.try_open().expect("partition"),
                target.try_open().expect("partition"),
            ];
            for lane in &mut lanes {
                lane.try_push(NonEmpty::from(b"x")).expect("occupy");
            }
            assert_eq!(
                source.try_move(&mut output, &target, 3),
                Err(Scatter::ONE_SHORT)
            );
            assert!(source.chunks().eq(parts.iter().copied()));
            assert!(output.is_empty());
            drop(lanes);
            assert_eq!(source.try_move(&mut output, &target, 3), Ok(3));
            assert!(output.chunks().flatten().eq(b"abc"));
            assert!(source.chunks().flatten().eq(b"d"));
        }
        assert_eq!(source.try_move(&mut output, &target, usize::MAX), Ok(rest));
        assert!(source.is_empty());
        assert!(origin.available() == origin.capacity());
        assert!(output.chunks().flatten().eq(bytes));
        drop(output);
        assert!(target.capacity() == origin.capacity());
    }

    let target = segments::raw::Inbox::try_new(segments::Plan {
        segments: 2,
        chains: 0,
    })
    .expect("target");
    let mut source = Scatter::held(&origin, &[b"a", b"b"]).expect("projection");
    let mut output = segments::raw::Retained::new();
    assert_eq!(source.try_move(&mut output, &target, 1), Ok(1));
    assert_eq!(
        source.try_move(&mut output, &target, 1),
        Err(Scatter::NO_CHAIN)
    );
    assert!(output.chunks().flatten().eq(b"a"));
    assert!(source.chunks().flatten().eq(b"b"));
    drop((output, source));
    assert!(origin.available() == origin.capacity());
}

#[test]
fn rejects_bad_ranges() {
    let pool = Scatter::metadata(3, 1).expect("pool");
    let mut body = segments::raw::Lane::new(&pool);
    for part in [b"ab", b"cd"] {
        body.try_push(NonEmpty::from(part)).expect("push");
    }
    let reversed = Range { start: 3, end: 1 };
    for (range, required) in [(5..9, 9), (reversed, 3)] {
        let Err(segments::Error::Boundary(cause)) = body.try_take(range) else {
            panic!("range must be refused");
        };
        assert_eq!(
            cause.into_parts(),
            (NonZero::new(required).expect("positive"), 4)
        );
        assert_eq!((body.len(), body.count().into_raw()), (4, 2));
    }
    assert!(body.try_take(0..0).expect("empty range").is_none());
    assert_eq!(body.len(), 4);
    assert!(body.try_take(3..3).expect("positive empty range").is_none());
    assert_eq!(body.contiguous(), Some(b"d".as_slice()));
    let data = body.try_take(0..1).expect("rest").expect("payload");
    assert!((&data).into_iter().flatten().eq(b"d"));
    drop(data);
    assert!(body.is_empty());
    assert!(pool.available() == pool.capacity());
    for (count, range, nodes, expected, tail) in [
        (3, 3..6, 2, b"def".as_slice(), b"".as_slice()),
        (2, 1..3, 2, b"bc", b"d"),
        (2, 3..4, 1, b"d", b""),
    ] {
        for part in [b"ab", b"cd", b"ef"].into_iter().take(count) {
            body.try_push(NonEmpty::from(part)).expect("push");
        }
        let data = body.try_take(range).expect("range").expect("payload");
        assert_eq!(
            (data.len().get(), data.count().get()),
            (expected.len(), nodes)
        );
        if nodes == 1 {
            assert!(pool.available() == pool.capacity());
        }
        assert!((&data).into_iter().flatten().eq(expected));
        assert_eq!(body.contiguous(), Some(tail));
        drop(data);
        body.clear();
        assert!(pool.available() == pool.capacity());
    }
}

#[test]
fn inbox_returns_owner() {
    let origin = Scatter::metadata(2, 1).expect("origin");
    let mut source = segments::raw::Lane::new(&origin);
    for (nodes, shortage, sibling) in [(2, Scatter::ONE_SHORT, b"x"), (4, Scatter::NO_CHAIN, b"y")]
    {
        for part in [b"a", b"b"] {
            source.try_push(NonEmpty::from(part)).expect("push");
        }
        let inbox = segments::raw::Inbox::try_new(segments::Plan {
            segments: nodes,
            chains: 1,
        })
        .expect("inbox");
        let mut occupied = inbox.try_open().expect("partition");
        let mut waiting = inbox.try_open().expect("partition");
        occupied.try_push(NonEmpty::from(b"x")).expect("occupy");
        if nodes == 4 {
            occupied.try_push(NonEmpty::from(b"y")).expect("row");
        }
        let data = source.try_take(0..2).expect("range").expect("payload");
        let (data, why) = waiting
            .try_append(data)
            .err()
            .expect("shortage")
            .into_parts();
        assert_eq!(why, shortage);
        assert!(waiting.is_empty());
        let old = occupied.pop().expect("old");
        assert_eq!(old.as_ref(), b"x");
        assert!(waiting.try_append(data).is_ok());
        let retry = if nodes == 2 {
            let (data, why) = occupied
                .try_append(Data::from(old))
                .err()
                .expect("full")
                .into_parts();
            assert_eq!(why, Scatter::NO_NODE);
            assert!(occupied.is_empty());
            Some(data)
        } else {
            None
        };
        assert_eq!(waiting.pop().expect("first").as_ref(), b"a");
        if let Some(data) = retry {
            assert!(occupied.try_append(data).is_ok());
        }
        assert_eq!(occupied.pop().expect("sibling").as_ref(), sibling);
        assert_eq!(waiting.pop().expect("second").as_ref(), b"b");
        assert!(waiting.is_empty());
        assert!(origin.available() == origin.capacity());
    }
}
