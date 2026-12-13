pub mod common;

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

use std::{cell::Cell, num::NonZero};

use common::{alloc::system::Tracker, buffer::scatter::Source};
use o3::buffer::{
    self, Residency as _,
    bytes::window::Snapshot,
    storage::{self, alloc::Error::Allocation, inline},
    write::{self, Init as _, Sink as _, consume::Consume as _},
};

#[test]
fn vector_admits_init() {
    let calls = Cell::new(Some(0));
    let mut out = Vec::with_capacity(4);
    let mut sink = Vec::new();
    for (bytes, fits) in [
        (&b""[..], true),
        (b"a", true),
        (b"bcd", true),
        (b"e", false),
    ] {
        out.try_init(&Source(bytes, &calls)).expect("admitted");
        sink.write_slice(bytes).expect("sink");
        assert_eq!(out, sink);
        assert_eq!(out.capacity() == 4, fits);
    }
    assert_eq!(calls.replace(Some(0)), Some(4));

    let pointer = out.as_ptr();
    let large = vec![0; out.capacity()];
    let failed = Tracker::fail_after(0, || out.try_init(&Source(&large, &calls)));
    assert_eq!(failed, Err(o3::alloc::Error::Exhausted));
    assert_eq!((out.as_slice(), calls.get()), (&b"abcde"[..], Some(0)));
    assert_eq!(out.as_ptr(), pointer);

    let mut append = write::Append::new(&mut out);
    append.try_init(b"<fg>").expect("suffix");
    assert_eq!(append.as_ref(), b"<fg>");
    assert_eq!(out, b"abcde<fg>");
}

#[test]
fn inline_admits_init() {
    let calls = Cell::new(Some(0));
    let mut out = inline::Bytes::<4>::new();
    let mut sink = inline::Bytes::<4>::new();
    for bytes in [&b""[..], b"a", b"bcd"] {
        out.try_init(&Source(bytes, &calls)).expect("admitted");
        sink.write_slice(bytes).expect("sink");
        assert_eq!(out, sink);
    }
    assert_eq!((out.as_ref(), out.available()), (&b"abcd"[..], 0));
    assert_eq!(calls.replace(Some(0)), Some(3));
    let Err(error) = out.try_init(&Source(b"e", &calls)) else {
        unreachable!("capacity")
    };
    assert_eq!(Err(error), sink.write_slice(b"e"));
    let (required, room) = error.into_parts();
    assert_eq!((required.get(), room), (1, 0));
    assert_eq!((out.as_ref(), calls.get()), (&b"abcd"[..], Some(0)));
    out.try_init(&Source(b"", &calls)).expect("empty source");
    assert_eq!(calls.get(), Some(1));

    let mut pair = inline::Bytes::<4>::new();
    assert!(pair.write_pair(b"ab", b"cde").is_err());
    assert_eq!(pair.as_ref(), b"ab");
    assert!(pair.write_slices([b"c", b"de"]).is_err());
    assert_eq!(pair.as_ref(), b"ab");
}

#[test]
fn snapshot_admits_init() {
    let calls = Cell::new(Some(0));
    let capacity = NonZero::new(4).expect("capacity");
    let mut out = Snapshot::<8>::try_copy(&[], capacity).expect("window");
    let mut sink = Snapshot::<8>::try_copy(&[], capacity).expect("window");
    for (bytes, resident) in [
        (&b""[..], 4),
        (b"a", 4),
        (b"bcd", 4),
        (b"e", 8),
        (b"fgh", 8),
    ] {
        out.try_init(&Source(bytes, &calls)).expect("admitted");
        sink.write_slice(bytes).expect("sink");
        assert_eq!(out.as_ref(), sink.as_ref());
        assert_eq!((out.resident(), sink.resident()), (resident, resident));
    }
    assert_eq!(calls.replace(Some(0)), Some(5));

    let failed = out.try_init(&Source(b"i", &calls));
    assert_eq!(failed, sink.write_slice(b"i"));
    assert!(matches!(failed, Err(storage::AllocError::Capacity(error))
        if { let (required, room) = error.into_parts(); (required.get(), room) == (1, 0) }));
    assert_eq!((out.as_ref(), calls.get()), (&b"abcdefgh"[..], Some(0)));

    out.try_consume(3).expect("consume");
    let pointer = out.as_ref().as_ptr();
    let held = buffer::View::new(&out).try_retain().expect("retained");
    out.try_init(&Source(b"ij", &calls)).expect("replacement");
    assert_eq!(
        (held.as_ref(), out.as_ref()),
        (&b"defgh"[..], &b"defghij"[..])
    );
    assert_ne!(out.as_ref().as_ptr(), pointer);
    drop(held);
    out.try_consume(2).expect("consume");
    let pointer = out.as_ref().as_ptr();
    out.try_init(&Source(b"kl", &calls)).expect("compaction");
    assert_eq!(out.as_ref(), b"fghijkl");
    assert_eq!(out.as_ref().as_ptr(), pointer.wrapping_sub(2));
    assert_eq!(calls.replace(Some(0)), Some(2));

    let mut empty = Snapshot::<8>::new();
    let idle = Tracker::begin();
    empty.try_init(&Source(b"", &calls)).expect("empty");
    idle.finish().assert_idle();
    assert_eq!(
        (empty.as_ref(), calls.replace(Some(0))),
        (&b""[..], Some(1))
    );
    let failed = Tracker::fail_after(0, || empty.try_init(&Source(b"ab", &calls)));
    assert!(matches!(
        failed,
        Err(storage::AllocError::Alloc(Allocation(_)))
    ));
    assert_eq!((empty.as_ref(), calls.get()), (&b""[..], Some(0)));
    empty.try_init(b"<ab>").expect("allocation");
    assert_eq!(empty.as_ref(), b"<ab>");
    Tracker::fail_after(0, || empty.try_init(&Source(b"e", &calls))).expect("exact retry");
    assert_eq!(empty.as_ref(), b"<ab>e");
    assert_eq!((empty.resident(), calls.get()), (5, Some(1)));
}
