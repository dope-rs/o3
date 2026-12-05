pub mod common;

use common::alloc::system::Tracker;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{mem::MaybeUninit, pin::Pin};

use o3::{
    base::cell::region,
    buffer::{
        Residency as _, hold, resident,
        segments::{
            self, queue,
            raw::{Header, Key},
        },
        storage::{self, Shared},
        write::consume::Consume as _,
    },
    depot::capacity::Count,
};

#[test]
fn borrows_prefixes() {
    let mut queue = queue::Fifo::try_with(queue::Capacity::new(Count::new(4), Count::new(2)))
        .expect("source queue");
    assert!(queue.prefix(usize::MAX).is_empty());
    for bytes in [b"ab", b"cd"] {
        queue
            .try_push(storage::Shared::<resident::State<'_>>::from(
                bytes.as_slice(),
            ))
            .as_ref()
            .expect("source owner");
    }
    queue.try_consume(2).expect("release first slot");
    queue
        .try_push(storage::Shared::<resident::State<'_>>::from(
            b"ef".as_slice(),
        ))
        .as_ref()
        .expect("reuse wrapped slot");
    assert!(queue.prefix(3).fragments().flatten().eq(b"cde"));
    assert!(queue.prefix(usize::MAX).fragments().flatten().eq(b"cdef"));
}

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
    let mut edge = MaybeUninit::uninit();
    let mut key = Key::EMPTY;
    let empty = queue.prefix(usize::MAX).get(0..0).expect("empty range");
    // SAFETY: the empty key and uninitialized edge are the final destination of this slice.
    unsafe {
        pool.get().try_bound(
            &empty,
            &retain,
            hold::Policy::compact(),
            &mut edge,
            &mut key,
        )
    }
    .expect("empty projection needs no copy authority");
    // SAFETY: the empty result still belongs to this root; no edge was initialized.
    assert_eq!(unsafe { pool.get().count(&key) }, segments::Count::EMPTY);
    assert!(key.is_empty());

    for bytes in [b"abc", b"def", b"ghi"] {
        queue
            .try_push(storage::Shared::<resident::State<'_>>::from(
                bytes.as_slice(),
            ))
            .as_ref()
            .expect("source owner");
    }
    for (wrapped, bytes) in [(false, b"abcdefghi"), (true, b"defghijkl")] {
        if wrapped {
            queue.try_consume(3).expect("release first slot");
            queue
                .try_push(storage::Shared::<resident::State<'_>>::from(
                    b"jkl".as_slice(),
                ))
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
                hold::Policy::compact(),
                &mut edge,
                &mut key,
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
                hold::Policy::compact(),
                &mut edge,
                &mut key,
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
            let mut edge = MaybeUninit::uninit();
            let mut key = Key::EMPTY;
            // SAFETY: this unchanged slice publishes into its empty final fields.
            unsafe {
                pool.get()
                    .try_bound(&slice, &retain, hold::Policy::share(), &mut edge, &mut key)
            }
            .expect("metadata and source remain reusable");
            if count == 0 {
                // SAFETY: an empty slice publishes no edge or nodes.
                assert_eq!(unsafe { pool.get().count(&key) }.into_raw(), count);
                assert!(
                    unsafe { pool.get().runs(&key) }
                        .1
                        .flat_map(|owner| owner.as_ref().iter())
                        .eq(&bytes[range])
                );
            } else {
                // SAFETY: successful nonempty admission initialized this exact retained edge.
                let held = unsafe { edge.assume_init() };
                // SAFETY: key and retained root remain paired until clearing.
                assert_eq!(unsafe { held.get().count(&key) }.into_raw(), count);
                assert!(
                    unsafe { held.get().runs(&key) }
                        .1
                        .flat_map(|owner| owner.as_ref().iter())
                        .eq(&bytes[range])
                );
                // SAFETY: all byte loans ended and this key is not used after clearing.
                unsafe { key.clear(held.get()) };
                drop(held);
            }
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
    let mut queue = queue::Fifo::try_with(queue::Capacity::new(Count::new(66), Count::new(2)))
        .expect("source queue");
    queue.try_push(first).as_ref().expect("first owner");
    queue.try_push(large).as_ref().expect("large owner");
    let pool = Header::<storage::NonEmpty<storage::Shared<resident::State<'_>>>>::try_new(
        segments::Plan {
            segments: 2,
            chains: 1,
        },
    )
    .expect("projected metadata");
    let retain = hold::Retention::<Shared>::default();
    let slice = queue.prefix(usize::MAX).get(0..4).expect("mixed range");
    let mut edge = MaybeUninit::uninit();
    let mut key = Key::EMPTY;
    // SAFETY: this valid nonempty slice publishes into its empty final fields.
    unsafe {
        pool.get().try_bound(
            &slice,
            &retain,
            hold::Policy::new(1, 2),
            &mut edge,
            &mut key,
        )
    }
    .expect("share small owner and copy large projection");
    // SAFETY: successful nonempty admission initialized this exact retained edge.
    let held = unsafe { edge.assume_init() };
    // SAFETY: each read uses the unchanged key from this root.
    assert!(
        unsafe { held.get().runs(&key) }
            .1
            .flat_map(|owner| owner.as_ref().iter())
            .eq(b"abxx")
    );
    {
        // SAFETY: no mutation occurs while these owner loans are used.
        let mut owners = unsafe { held.get().runs(&key) }.1;
        assert_eq!(
            owners.next().expect("shared owner").as_ref().as_ptr(),
            first_at
        );
        assert_ne!(
            owners.next().expect("copied owner").as_ref().as_ptr(),
            large_at
        );
    }
    // SAFETY: all byte loans ended and this key is not used after clearing.
    let source = unsafe { key.into_data(held) };
    assert_eq!(source.resident(), 4);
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
            let mut edge = MaybeUninit::uninit();
            let mut key = Key::EMPTY;
            // SAFETY: this valid slice publishes only to the empty key and uninitialized edge.
            let error = unsafe {
                pool.get().try_bound(
                    &slice,
                    &retain,
                    hold::Policy::new(8, 2),
                    &mut edge,
                    &mut key,
                )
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
                    .try_bound(&slice, &retain, hold::Policy::share(), &mut edge, &mut key)
            }
            .expect("all metadata was returned");
            // SAFETY: the successful nonempty retry initialized this exact edge.
            let shared = unsafe { edge.assume_init() };
            // SAFETY: key and shared still name this same root and its four published nodes.
            assert_eq!(unsafe { shared.get().count(&key) }.into_raw(), 4);
            assert_eq!(pool.get().available().segments, 0);
            assert_eq!(pool.get().available().chains, 0);
            // SAFETY: this key is no longer read after clearing; sibling remains independent.
            unsafe { key.clear(shared.get()) };
            drop(shared);
            // SAFETY: sibling is the unchanged key inserted in this root above.
            assert_eq!(
                unsafe { pool.get().runs(&sibling) }
                    .1
                    .next()
                    .map(|owner| owner.as_ref()),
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
    let (output, error) = empty
        .try_replace(Some(owner(b"decoded")))
        .err()
        .expect("no spare node")
        .into_parts();
    assert!(
        matches!(error, segments::Error::SegmentCapacity(e) if e.requested.get() == 1 && e.available == 0)
    );
    body.try_replace(Some(output)).expect("reuse occupied tail");
    assert_eq!(body.contiguous(), Some(b"decoded".as_slice()));
    assert_eq!(pool.get().available().segments, 1);
    assert_eq!(pool.get().available().chains, 1);
    body.try_replace(None).expect("release the final node");
    assert_eq!(body.count(), segments::Count::EMPTY);
    assert_eq!(sibling.contiguous(), Some(b"x".as_slice()));
    drop(sibling);
    assert!(pool.get().available() == pool.get().capacity());
}

#[test]
fn recycles_owner_slots() -> Result<(), &'static str> {
    let cap = queue::Capacity::new(Count::new(3), Count::new(2));
    let mut queue =
        queue::Fifo::<Shared>::try_with(cap).expect("the two-owner recycle queue must allocate");
    let first = (storage::Shared::try_copy(&[1])).expect("the first recycle owner must allocate");
    let second = (storage::Shared::try_copy(&[2])).expect("the second recycle owner must allocate");
    let third =
        (storage::Shared::try_copy(&[3])).expect("the rejected recycle owner must allocate");
    let address = third.as_ref().as_ptr();
    queue
        .try_push(first)
        .as_ref()
        .expect("required fixture outcome");
    queue
        .try_push(second)
        .as_ref()
        .expect("required fixture outcome");
    let rejected = queue
        .try_push(third)
        .err()
        .ok_or("the segment ring is full")?;
    let (third, error) = rejected.into_parts();
    assert_eq!(error, queue::Error::Segments { capacity: 2 });
    assert_eq!(third.as_ref().as_ptr(), address);

    let () = (queue.try_consume(1)).expect("the queued one-byte prefix must be consumable");
    queue
        .try_push(third)
        .as_ref()
        .expect("required fixture outcome");
    assert_eq!(queue.segments(), 2);
    assert_eq!(queue.spare_len(), 1);
    Ok(())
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

    let contig = queue
        .prefix(usize::MAX)
        .get(1..4)
        .expect("range lies within the first segment")
        .contiguous()
        .expect("range has one owner");
    assert_eq!(contig, b"irs");
    assert_eq!(contig.as_ptr(), alloc.wrapping_add(1));
    assert!(
        queue
            .prefix(usize::MAX)
            .get(4..7)
            .expect("range spans the segment boundary")
            .contiguous()
            .is_none()
    );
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
fn advances_cursor() {
    let cap = queue::Capacity::new(Count::new(9), Count::new(3));
    let mut queue = (queue::Fifo::try_with(cap)).expect("the cursor queue must allocate");
    for bytes in [b"abc", b"def", b"ghi"] {
        queue
            .try_push(storage::Shared::<resident::State<'_>>::from(
                bytes.as_slice(),
            ))
            .as_ref()
            .expect("cursor segment");
    }

    let mut cursor = queue.cursor();
    cursor.seek(1).expect("first segment");
    let mut copied = [0; 4];
    queue::Array::try_new(&cursor, 2)
        .expect("required fixture outcome")
        .copy(&mut copied);
    assert_eq!(&copied, b"cdef");

    cursor.seek(3).expect("second segment");
    let rejected = queue::Array::<_, 1>::try_new(&cursor, 2);
    let bounds = rejected.err().expect("assertion failed: rejected.is_err()");
    assert_eq!(bounds.offset, 2);
    assert_eq!(bounds.amount, 1);
    assert_eq!(bounds.floor, 3);
    assert_eq!(bounds.ceiling, 9);

    cursor.seek(9).expect("queue end");
    queue::Array::<_, 0>::try_new(&cursor, 9)
        .expect("required fixture outcome")
        .copy(&mut []);
    assert!(cursor.seek(5).is_err());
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
    let first = Shared::try_copy(b"abc").map_err(|_| "first")?;
    let second = Shared::try_copy(b"def").map_err(|_| "second")?;
    let third = Shared::try_copy(b"gh").map_err(|_| "third")?;
    let measure = Tracker::begin();
    fifo.try_push(first.try_clone().map_err(|_| "first alias")?)
        .map_err(|_| "first slot")?;
    fifo.try_push(second.try_clone().map_err(|_| "second alias")?)
        .map_err(|_| "second slot")?;
    fifo.try_consume(4).map_err(|_| "prefix")?;
    fifo.try_push(third.try_clone().map_err(|_| "third alias")?)
        .map_err(|_| "reused slot")?;
    let mut output = [0; 4];
    queue::Array::try_new(&fifo.cursor(), 0)
        .map_err(|_| "range")?
        .copy(&mut output);
    assert_eq!(output, *b"efgh");
    assert_eq!(fifo.segments(), 2);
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
