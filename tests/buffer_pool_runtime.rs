pub mod common;

use common::{alloc::system::Tracker, buffer::domain::Capacity};
use o3::buffer::{
    Residency,
    pool::{
        CreateError, LayoutError, Pool, Span,
        borrowed::{Error, Source},
        state::Initialized,
    },
    raw::Retain,
    storage::Shared,
    write::{Sink as _, SpareExt as _},
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

#[test]
fn owns_single_allocation() {
    let (lease, count) = Tracker::count(|| Span::try_new(8));
    let mut lease = lease.expect("span");
    assert_eq!((count, lease.capacity().get()), (1, 8));
    lease.try_append(b"payload").expect("fits").commit();
    assert_eq!(lease.freeze().as_ref(), b"payload");
    assert!(matches!(
        Span::try_new(0),
        Err(CreateError::Layout(LayoutError::ZeroCapacity))
    ));
}

#[test]
fn prefix_keeps_spare() {
    let pool = Pool::try_new(1, 12).expect("pool");
    let mut lease = pool.try_copy_mut(b"abcdef").expect("fits").expect("slot");
    let pointer = lease.as_slice().as_ptr();
    for (offset, width, error) in [
        (5, 2, lease.try_prefix::<2>(5).err()),
        (7, 0, lease.try_prefix::<0>(7).err()),
        (usize::MAX, 1, lease.try_prefix::<1>(usize::MAX).err()),
    ] {
        let error = error.expect("outside prefix");
        assert_eq!((error.offset, error.width, error.len), (offset, width, 6));
    }
    assert_eq!(lease.as_slice(), b"abcdef");

    {
        let mut edit = lease.try_prefix::<2>(1).expect("interior");
        *edit.prefix() = *b"XY";
        edit.write_slice(b"gh").expect("stage");
        Capacity(4).rejects(edit.write_slice(b"too-long"), 8);
        assert_eq!(edit.len(), 2);
        assert_eq!(edit.prefix(), b"XY");
    }
    assert_eq!(lease.as_slice(), b"aXYdef");
    let mut edit = lease.try_prefix::<2>(4).expect("last two");
    *edit.prefix() = *b"QR";
    edit.write_slice(b"ij").expect("replacement");
    assert_eq!(edit.prefix(), b"QR");
    edit.commit();
    assert_eq!(lease.as_slice(), b"aXYdQRij");
    let mut edit = lease.try_prefix::<0>(8).expect("at end");
    edit.write_slice(b"KL").expect("tail");
    edit.commit();
    assert_eq!(lease.as_slice(), b"aXYdQRijKL");
    assert_eq!(lease.as_slice().as_ptr(), pointer);
    assert_eq!(pool.available(), 0);
    drop(lease);
    assert_eq!(pool.available(), 1);
}

#[test]
fn copies_with_ownership() {
    let pool = Pool::try_new(1, 4).expect("pool");
    Capacity(4).rejects(pool.try_copy_mut(b"large"), 5);
    assert_eq!(pool.available(), 1);
    let frozen = pool
        .try_copy_mut(b"body")
        .expect("fits")
        .expect("slot")
        .freeze();
    assert_eq!(frozen.as_ref(), b"body");
    assert_eq!(pool.available(), 0);
    assert!(pool.try_copy_mut(b"next").expect("full").is_none());
    drop(frozen);
    assert_eq!(pool.available(), 1);
}

fn last_clone<O: Retain + Residency>(pool: &Pool, body: Shared<O>, bytes: &[u8]) {
    let clone = body.try_clone().expect("clone");
    assert_eq!(body.as_ref(), bytes);
    assert!(pool.acquire().is_none());
    drop(body);
    assert_eq!(clone.resident(), 16);
    assert_eq!(clone.as_ref(), bytes);
    assert!(pool.acquire().is_none());
}

#[test]
fn returns_after_last_clone() {
    let pool = Pool::try_new(2, 16).expect("pool");
    let _first = pool.acquire().expect("first");
    let span = pool.try_copy_mut(b"body").expect("fits").expect("slot");
    last_clone(&pool, span.freeze().into_shared(), b"body");
    assert!(pool.acquire().is_some());
}

#[test]
fn outlives_pool() {
    let pool = Pool::try_new(1, 8).expect("pool");
    let body = pool
        .try_copy_mut(b"abc")
        .expect("fits")
        .expect("slot")
        .freeze();
    drop(pool);
    assert_eq!(body.as_ref(), b"abc");
}

#[test]
fn transfers_cursor_owner() {
    let pool = Pool::try_new(1, 16).expect("pool");
    let mut span = pool.borrow().expect("slot");
    span.try_append(b"shared-body").expect("fits").commit();
    let source = span.as_ref().as_ptr();
    let body = span.freeze();
    assert_eq!(body.as_ref().as_ptr(), source);
    last_clone(&pool, body, b"shared-body");
    assert_eq!(pool.available(), 1);
}

#[test]
fn source_reuses_range() {
    let pool = Pool::<Initialized>::try_new(1, 32).expect("pool");
    for (length, suffix) in [(33, 0), (16, 17), (0, usize::MAX)] {
        let result = Source::<{ usize::MAX }>::try_new(&pool, length, suffix);
        assert_eq!(
            result.err(),
            Some(Error::Capacity {
                length,
                suffix,
                capacity: pool.capacity()
            })
        );
        assert_eq!(pool.available(), 1);
    }
    let split = Source::<17>::try_new(&pool, 16, 8);
    assert_eq!(
        split.err(),
        Some(Error::Partition {
            suffix: 17,
            length: 16
        })
    );

    let source = Source::<4>::try_new(&pool, 16, 8).expect("range");
    Tracker::assert_idle(|| {
        let mut previous = None;
        for _ in 0..2 {
            let mut slot = source.acquire().expect("slot");
            let pointer = slot.as_slice().as_ptr();
            assert_eq!(*previous.get_or_insert(pointer), pointer);
            assert_eq!((slot.len(), slot.resident()), (16, 32));
            let (prefix, suffix) = slot.split_mut();
            prefix.fill(b'B');
            *suffix = *b"tail";
            assert!(source.acquire().is_none());
            let whole = slot.into_whole();
            assert_eq!(whole.as_slice(), b"BBBBBBBBBBBBtail");
            assert_eq!(whole.as_slice().as_ptr(), pointer);
            assert_eq!(pool.available(), 0);
            drop(whole);
            assert_eq!(pool.available(), 1);
        }
    });
}

#[test]
fn reject_keeps_payload() {
    let pool = Pool::<Initialized>::try_new(1, 32).expect("pool");
    let source = Source::<0>::try_new(&pool, 16, 8).expect("range");
    let mut slot = source.acquire().expect("slot");
    slot.as_mut_slice().fill(0x42);
    let base = slot.as_slice().as_ptr();
    Tracker::assert_idle(|| {
        for (head, tail, error) in [
            (
                9,
                8,
                Error::Prefix {
                    requested: 9,
                    available: 8,
                },
            ),
            (
                8,
                9,
                Error::Suffix {
                    requested: 9,
                    available: 8,
                },
            ),
        ] {
            assert_eq!(slot.framing().try_reserve(head, tail).err(), Some(error));
        }
        {
            let framing = slot.framing();
            let frame = framing.try_reserve(8, 8).expect("frame");
            assert_eq!(frame.len(), 32);
            assert_eq!(frame.payload_end(), 24);
        }
        assert_eq!(slot.len(), 16);
        assert_eq!(slot.as_slice().as_ptr(), base);
        assert_eq!(slot.as_slice(), [0x42; 16]);
        assert_eq!(pool.available(), 0);
        slot.truncate(8);
        slot.truncate(usize::MAX);
        let mut framing = slot.framing();
        let front = framing.headroom_mut();
        assert_eq!(front.len(), 8);
        front[4..].fill(0x41);
        let wire = framing.try_reserve(4, 16).expect("frame").join();
        assert_eq!(wire.len(), 28);
        wire[12..].fill(0x43);
        let frozen = slot.freeze();
        assert_eq!(frozen.as_slice().as_ptr().wrapping_add(4), base);
        assert_eq!(&frozen.as_ref()[..4], [0x41; 4]);
        assert_eq!(&frozen.as_ref()[4..12], [0x42; 8]);
        assert_eq!(&frozen.as_ref()[12..], [0x43; 16]);
        assert_eq!(frozen.resident(), 32);
        assert!(source.acquire().is_none());
        drop(frozen);
        assert_eq!(pool.available(), 1);
    });
}
