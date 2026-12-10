pub mod common;

use common::alloc::system::Tracker;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{mem::MaybeUninit, pin::Pin, ptr};

use o3::{
    base::cell::region,
    buffer::{
        Residency as _, hold, resident,
        segments::{
            self, queue,
            raw::{Data, Header, Key, Retained},
        },
        storage::{self, Shared, inline},
        write::consume::Consume as _,
    },
    depot::capacity::Count,
};

#[test]
fn projects_suffixes() -> Result<(), &'static str> {
    let mut queue = queue::Fifo::try_with(queue::Capacity::new(Count::new(9), Count::new(3)))
        .expect("source queue");
    let retain = hold::Retention::<storage::Shared<resident::State<'_>>>::default();
    let pool = Header::<storage::NonEmpty<storage::Shared<resident::State<'_>>>>::try_new(
        segments::Plan {
            segments: 3,
            chains: 1,
        },
    )
    .expect("metadata");
    let mut held = Retained::new();
    let empty = queue.prefix(usize::MAX).get(0..0).expect("empty range");
    // SAFETY: the empty key and uninitialized edge are the final destination of this slice.
    unsafe {
        pool.get()
            .try_bound(&empty, &retain, hold::Policy::new(usize::MAX, 0), &mut held)
    }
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
        let suffix = queue
            .prefix(usize::MAX)
            .get(4..9)
            .expect("middle-owner suffix");
        let short = Header::<storage::NonEmpty<storage::Shared<resident::State<'_>>>>::try_new(
            segments::Plan {
                segments: 1,
                chains: 0,
            },
        )
        .expect("insufficient metadata");
        // SAFETY: failed admission leaves this empty key and uninitialized edge unchanged.
        let error = unsafe {
            short.get().try_bound(
                &suffix,
                &retain,
                hold::Policy::new(usize::MAX, 0),
                &mut held,
            )
        }
        .err()
        .ok_or("segment shortage precedes descriptor and copy failures")?;
        assert!(matches!(
            error,
            queue::RetainError::Segments(segments::Error::SegmentCapacity(cause))
                if cause.requested.get() == 2 && cause.available == 1
        ));
        assert!(short.get().available() == short.get().capacity());
        // SAFETY: the preceding failure did not initialize the destination.
        let error = unsafe {
            pool.get().try_bound(
                &suffix,
                &retain,
                hold::Policy::new(usize::MAX, 0),
                &mut held,
            )
        }
        .err()
        .ok_or("nonempty copy requires authority")?;
        assert_eq!(
            error,
            queue::RetainError::Copy(hold::CopyError::Authority(resident::BindError::Unbound))
        );
        assert!(pool.get().available() == pool.get().capacity());

        for (range, count) in [(0..9, 3), (3..9, 2), (4..9, 2), (9..9, 0)] {
            let slice = queue
                .prefix(usize::MAX)
                .get(range.clone())
                .expect("suffix range");
            let mut held = Retained::new();
            // SAFETY: this unchanged slice publishes into its empty final fields.
            unsafe {
                pool.get()
                    .try_bound(&slice, &retain, hold::Policy::new(0, usize::MAX), &mut held)
            }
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
            let free = pool.get().available();
            assert_eq!(held.count().into_raw() as usize, count);
            assert_eq!(
                (free.segments, free.chains),
                (3 - count, usize::from(count < 2))
            );
            assert_eq!(held.take().map_or(0, |data| data.resident()), 3 * count);
        }
    }
    Ok(())
}

#[test]
fn projects_mixed_owners() {
    let first = Shared::try_copy(b"ab").expect("small owner");
    let large = Shared::try_copy(&[b'x'; 64]).expect("large owner");
    let first_at = first.as_ref().as_ptr();
    let large_at = large.as_ref().as_ptr();
    let mut queue = queue::Fifo::try_with(queue::Capacity::new(Count::new(68), Count::new(4)))
        .expect("source queue");
    queue.try_push(first).as_ref().expect("first owner");
    for bytes in [b"c", b"d"] {
        let owner = Shared::try_copy(bytes).expect("middle owner");
        queue.try_push(owner).as_ref().expect("source owner");
    }
    queue.try_push(large).as_ref().expect("large owner");
    let pool = Header::<storage::NonEmpty<storage::Shared<resident::State<'_>>>>::try_new(
        segments::Plan {
            segments: 4,
            chains: 1,
        },
    )
    .expect("projected metadata");
    let retain = hold::Retention::<Shared>::default();
    let slice = queue.prefix(usize::MAX).get(0..6).expect("mixed range");
    let mut held = Retained::new();
    // SAFETY: this valid nonempty slice publishes into its empty final fields.
    unsafe {
        pool.get()
            .try_bound(&slice, &retain, hold::Policy::new(1, 2), &mut held)
    }
    .expect("share small owner and copy large projection");
    assert!(held.chunks().flatten().eq(b"abcdxx"));
    {
        let mut chunks = held.chunks();
        assert_eq!(chunks.next().expect("shared bytes").as_ptr(), first_at);
        assert_ne!(chunks.last().expect("copied bytes").as_ptr(), large_at);
    }
    let mut source = held.take().expect("nonempty projection").into_inline();
    assert_eq!(source.resident(), 6);
    let mut offset = 3;
    let mut charge = hold::Charge::default();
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
    drop(source);
    assert!(pool.get().available() == pool.get().capacity());
}

#[test]
fn restores_projection() -> Result<(), &'static str> {
    let mut domain = resident::Domain::new();
    region::Token::scope_pinned(
        Pin::new(&mut domain),
        |token, domain| -> Result<(), &'static str> {
            let budget = domain
                .get_mut()
                .try_budget(2, token.proof())
                .expect("two copied bytes");
            let mut retain = hold::Retention::<storage::Shared<resident::State<'_>>>::default();
            retain.try_bind(budget).expect("copy authority");
            let mut queue =
                queue::Fifo::try_with(queue::Capacity::new(Count::new(76), Count::new(4)))
                    .expect("source queue");
            for owner in [
                storage::Shared::<resident::State<'_>>::from(b"abcdefgh".as_slice()),
                storage::Shared::<resident::State<'_>>::from(b"ij".as_slice()),
                storage::Shared::<resident::State<'_>>::from(b"kl".as_slice()),
                storage::Shared::<resident::State<'_>>::from(
                    Shared::try_copy(&[b'm'; 64]).expect("owned source"),
                ),
            ] {
                queue.try_push(owner).as_ref().expect("source owner");
            }
            let pool = Header::<storage::NonEmpty<storage::Shared<resident::State<'_>>>>::try_new(
                segments::Plan {
                    segments: 5,
                    chains: 1,
                },
            )
            .expect("projected metadata");
            let mut sibling = Key::EMPTY;
            let owner = storage::NonEmpty::try_new(storage::Shared::<resident::State<'_>>::from(
                b"x".as_slice(),
            ))
            .expect("nonempty sibling");
            // SAFETY: sibling is this root's empty final key and is held until clearing.
            unsafe { sibling.try_insert(pool.get(), owner) }
                .as_ref()
                .expect("independent source");
            let spare = pool.get().available();
            let slice = queue
                .prefix(usize::MAX)
                .get(0..14)
                .expect("one unread owner after failure");
            let mut held = Retained::new();
            // SAFETY: this valid slice publishes only to the empty key and uninitialized edge.
            let error = unsafe {
                pool.get()
                    .try_bound(&slice, &retain, hold::Policy::new(8, 2), &mut held)
            }
            .err()
            .ok_or("second copy exceeds the unchanged budget")?;
            assert!(matches!(
                error,
                queue::RetainError::Copy(hold::CopyError::Resident(
                    resident::AllocError::Budget(cause)
                )) if cause.into_parts().0.get() == 2 && cause.into_parts().1 == 0
            ));
            assert_eq!(budget.resident(), 0);
            assert!(pool.get().available() == spare);
            let mut bytes = [0; 14];
            queue::Array::try_new(&queue.cursor(), 0)
                .expect("unchanged source range")
                .copy(&mut bytes);
            assert_eq!(&bytes, b"abcdefghijklmm");

            // SAFETY: failed retention restored the same uninitialized destination.
            unsafe {
                pool.get()
                    .try_bound(&slice, &retain, hold::Policy::new(0, usize::MAX), &mut held)
            }
            .expect("all metadata was returned");
            assert_eq!(held.count().into_raw(), 4);
            assert!(
                pool.get().available()
                    == segments::Plan {
                        segments: 0,
                        chains: 0,
                    }
            );
            drop(held);
            // SAFETY: sibling is the unchanged key inserted in this root above.
            assert_eq!(
                unsafe { pool.get().contiguous(&sibling) },
                Some(b"x".as_slice())
            );
            // SAFETY: the last sibling loan ended and its key is no longer used.
            unsafe { sibling.clear(pool.get()) };
            assert!(pool.get().available() == pool.get().capacity());
            Ok(())
        },
    )
}

#[test]
fn replaces_full_partition() {
    let pool = Header::try_new(segments::Plan {
        segments: 3,
        chains: 1,
    })
    .expect("three slots");
    let mut body = segments::raw::Partition::new(pool.get());
    let mut sibling = segments::raw::Partition::new(pool.get());
    let owner =
        |bytes: &'static [u8]| storage::NonEmpty::try_new(Shared::from(bytes)).expect("nonempty");
    sibling
        .try_replace(Some(owner(b"x")))
        .expect("independent slot");
    for bytes in [b"a", b"b"] {
        body.try_push(owner(bytes)).expect("input slot");
    }
    let mut empty = segments::raw::Partition::new(pool.get());
    let Err(rejected) = empty.try_replace(Some(owner(b"decoded"))) else {
        panic!("no spare node");
    };
    let (output, error) = rejected.into_parts();
    assert!(
        matches!(error, segments::Error::SegmentCapacity(e) if e.requested.get() == 1 && e.available == 0)
    );
    body.try_replace(Some(output)).expect("reuse occupied tail");
    assert_eq!(body.contiguous(), Some(b"decoded".as_slice()));
    let free = pool.get().available();
    assert_eq!((free.segments, free.chains), (1, 1));
    body.try_replace(None).expect("release the final node");
    assert_eq!(body.count(), segments::Count::EMPTY);
    assert_eq!(sibling.contiguous(), Some(b"x".as_slice()));
    drop(sibling);
    assert!(pool.get().available() == pool.get().capacity());
}

#[test]
fn rejects_byte_overflow() -> Result<(), &'static str> {
    let cap = queue::Capacity::new(Count::new(2), Count::new(1));
    let mut queue = (queue::Fifo::try_with(cap)).expect("the byte-overflow queue must allocate");
    let (first, rejected) = (
        (storage::Shared::try_copy(b"ab")).expect("the byte-overflow owners must allocate"),
        (storage::Shared::try_copy(b"c")).expect("the byte-overflow owners must allocate"),
    );
    let address = rejected.as_ref().as_ptr();
    queue
        .try_push(first)
        .as_ref()
        .expect("required fixture outcome");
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
    let first =
        (storage::Shared::try_copy(b"first")).expect("the first boundary owner must allocate");
    let alloc = first.as_ref().as_ptr();
    let cap = queue::Capacity::new(Count::new(11), Count::new(2));
    let mut queue = (queue::Fifo::try_with(cap)).expect("the boundary queue must allocate");
    queue
        .try_push(first)
        .as_ref()
        .expect("required fixture outcome");
    let second =
        (storage::Shared::try_copy(b"second")).expect("the second boundary owner must allocate");
    queue
        .try_push(second)
        .as_ref()
        .expect("required fixture outcome");

    let mut parts = queue
        .prefix(usize::MAX)
        .get(1..4)
        .expect("range lies within the first segment")
        .fragments();
    let contig = parts.next().expect("range has one owner");
    assert_eq!(contig, b"irs");
    assert_eq!(contig.as_ptr(), alloc.wrapping_add(1));
    assert!(parts.next().is_none());
    assert_eq!(
        queue
            .prefix(usize::MAX)
            .get(4..7)
            .expect("range spans the segment boundary")
            .fragments()
            .collect::<Vec<_>>(),
        [b"t".as_slice(), b"se".as_slice()]
    );
}

#[test]
fn reads_cursor_arrays() {
    let cap = queue::Capacity::new(Count::new(9), Count::new(3));
    let mut queue = (queue::Fifo::try_with(cap)).expect("the cursor queue must allocate");
    let first = b"abc";
    for bytes in [first, b"def", b"ghi"] {
        queue
            .try_push(storage::Shared::<resident::State<'_>>::from(
                bytes.as_slice(),
            ))
            .as_ref()
            .expect("cursor segment");
    }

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
fn commits_bounded_prefix() -> Result<(), &'static str> {
    for amount in 0..=9 {
        let cap = queue::Capacity::new(Count::new(9), Count::new(3));
        let mut source = queue::Fifo::try_with(cap).map_err(|_| "queue")?;
        for bytes in [b"ab".as_slice(), b"cde", b"fghi"] {
            source
                .try_push(Shared::try_copy(bytes).map_err(|_| "owner")?)
                .map_err(|_| "slot")?;
        }
        let rejected = queue::Drain::try_new(&mut source, 10)
            .err()
            .ok_or("bounds")?;
        assert_eq!(
            rejected.into_parts(),
            (std::num::NonZero::<usize>::MIN.saturating_add(9), 9)
        );
        drop(queue::Drain::try_new(&mut source, amount).map_err(|_| "admission")?);
        assert_eq!(source.len(), 9);
        let drain = queue::Drain::try_new(&mut source, amount).map_err(|_| "retry")?;
        assert!(drain.fragments().flatten().eq(&b"abcdefghi"[..amount]));
        let ((), activity) = Tracker::measure(|| drain.commit());
        assert_eq!([activity[0], activity[1]], [0, 0]);
        assert_eq!(
            activity[2],
            [2, 5, 9].into_iter().filter(|&end| end <= amount).count()
        );
        assert!(
            source
                .prefix(usize::MAX)
                .fragments()
                .flatten()
                .eq(&b"abcdefghi"[amount..])
        );
        let result = queue::Array::<_, 1>::try_new(&source.cursor(), usize::MAX);
        assert!(
            matches!(result, Err(queue::Bounds { offset: usize::MAX, amount: 1, floor: 0, ceiling }) if ceiling == 9 - amount)
        );
        source
            .try_consume(9 - amount)
            .map_err(|_| "remaining prefix")?;
        source
            .try_push(Shared::try_copy(b"next").map_err(|_| "next")?)
            .map_err(|_| "reused slot")?;
        let mut bytes = [0; 4];
        queue::Array::try_new(&source.cursor(), 0)
            .map_err(|_| "reused range")?
            .copy(&mut bytes);
        assert_eq!(bytes, *b"next");
    }
    Ok(())
}

#[test]
fn releases_queue_edges() -> Result<(), &'static str> {
    let capacity = queue::Capacity::new(Count::new(8), Count::new(2));
    let mut fifo = queue::Fifo::try_with(capacity).map_err(|_| "queue")?;
    assert!(fifo.prefix(usize::MAX).is_empty());
    let first = Shared::try_copy(b"abc").map_err(|_| "first")?;
    let second = Shared::try_copy(b"def").map_err(|_| "second")?;
    let third = Shared::try_copy(b"gh").map_err(|_| "third")?;
    let measure = Tracker::begin();
    fifo.try_push(first.try_clone().map_err(|_| "first alias")?)
        .map_err(|_| "first slot")?;
    fifo.try_push(second.try_clone().map_err(|_| "second alias")?)
        .map_err(|_| "second slot")?;
    let (rejected, error) = fifo
        .try_push(third.try_clone().map_err(|_| "third alias")?)
        .err()
        .ok_or("the segment ring is full")?
        .into_parts();
    assert_eq!(error, queue::Error::Segments { capacity: 2 });
    assert_eq!(rejected.as_ref().as_ptr(), third.as_ref().as_ptr());
    fifo.try_consume(4).map_err(|_| "prefix")?;
    fifo.try_push(rejected).map_err(|_| "reused slot")?;
    assert!(fifo.prefix(3).fragments().flatten().eq(b"efg"));
    assert!(fifo.prefix(usize::MAX).fragments().flatten().eq(b"efgh"));
    let mut output = [0; 4];
    queue::Array::try_new(&fifo.cursor(), 0)
        .map_err(|_| "range")?
        .copy(&mut output);
    assert_eq!(output, *b"efgh");
    assert_eq!((fifo.segments(), fifo.spare_len()), (2, 4));
    let activity = measure.finish();
    assert_eq!(activity.allocations, 0);
    assert_eq!(activity.deallocations, 0);
    assert_eq!(Tracker::counts(|| drop(fifo)).1, [0, 1]);
    assert_eq!(
        (first.as_ref(), second.as_ref(), third.as_ref()),
        (b"abc".as_slice(), b"def".as_slice(), b"gh".as_slice())
    );
    Ok(())
}
