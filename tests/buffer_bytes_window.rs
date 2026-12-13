pub mod common;

use std::{hint, num};

use common::alloc::system::Tracker;
use o3::{
    alloc,
    buffer::{
        self, Residency as _,
        bytes::window::Snapshot,
        storage::{self, alloc::Error::Allocation},
        write::{Sink as _, consume::Consume},
    },
};

#[global_allocator]
static ALLOCATOR: Tracker = Tracker;

fn spare<const MAX: usize>(window: &Snapshot<MAX>, consumed: usize) -> usize {
    window.resident() - consumed - window.remaining()
}

#[test]
fn retains_selection() {
    let (built, cold) = Tracker::measure(|| {
        Snapshot::<8>::try_copy(b"xxabcdef", num::NonZero::new(8).expect("capacity"))
    });
    let mut source = built.expect("window");
    source.try_consume(2).expect("suffix");
    let view = buffer::View::new(&source)
        .try_get(1..4)
        .expect("selected range");
    assert_eq!(view.resident(), 8);
    let address = view.as_slice().as_ptr();
    let empty = view.get(1..1).expect("empty selection");
    assert_eq!(empty.resident(), 0);
    let (retained, empty) = Tracker::assert_idle(|| (view.try_retain(), empty.try_retain()));
    let retained = retained.expect("retained selection");
    let empty = empty.expect("empty selection");
    assert_eq!(retained.as_ref().as_ptr(), address);
    assert!(empty.is_empty());
    Tracker::assert_idle(|| drop(source));
    assert_eq!(retained.as_ref(), b"bcd");
    let release = Tracker::begin();
    drop(retained);
    release.assert_freed(cold[0], cold[1]);
    drop(empty);
}

#[test]
fn freeze_retains_extent() {
    let capacity = num::NonZero::new(4).expect("capacity");
    let mut window = Snapshot::<8>::try_copy(b"abcd", capacity).expect("window");
    window.try_consume(3).expect("consume");
    assert_eq!(window.freeze().as_ref(), b"d");
    let mut window = Snapshot::<8>::try_copy(&[], capacity).expect("empty window");
    let before = (window.as_ref().as_ptr(), spare(&window, 0));
    let hot = Tracker::begin();
    window.write_slices([]).expect("empty batch");
    window.write_slices([&[][..]; 2]).expect("empty slices");
    hot.finish().assert_idle();
    assert_eq!((window.as_ref().as_ptr(), spare(&window, 0)), before);
    assert!(window.freeze().is_empty());
}

#[test]
fn batch_failure_is_inert() {
    let mut window = Snapshot::<8>::try_copy(b"abcd", num::NonZero::new(4).expect("capacity"))
        .expect("window allocation");
    let retained = buffer::View::new(&window).try_retain().expect("prefix");
    window.try_consume(3).expect("consumed prefix");
    let pointer = window.as_ref().as_ptr();
    let before = (window.remaining(), spare(&window, 3));
    assert_eq!(before, (1, 0));
    let (result, next) = Tracker::assert_idle(|| {
        Tracker::fail_after(0, || {
            let result = window.write_slices([b"efgh".as_slice(), b"ijkl"]);
            let next = alloc::Global.try_box(0u8);
            (result, next)
        })
    });
    assert!(matches!(result, Err(storage::AllocError::Capacity(error))
        if error.into_parts() == (num::NonZero::<usize>::MIN.saturating_add(3), 3)));
    assert!(matches!(next, Err(alloc::Exhausted)));
    assert_eq!(window.as_ref().as_ptr(), pointer);
    assert_eq!((window.remaining(), spare(&window, 3)), before);
    assert_eq!(window.as_ref(), b"d");
    assert_eq!(retained.as_ref(), b"abcd");
    window
        .write_slices([b"e".as_slice(), b"f"])
        .expect("whole batch");
    assert_eq!(window.as_ref(), b"def");
}

#[test]
fn keeps_exhausted_batch() {
    for (capacity, shared, pair) in [
        (4, false, false),
        (4, true, false),
        (5, true, false),
        (5, true, true),
    ] {
        let cap = num::NonZero::new(capacity).expect("capacity");
        let mut window = Snapshot::<8>::try_copy(&[], cap).expect("window allocation");
        window.write_slice(b"abcd").expect("initial prefix");
        let retained = shared.then(|| buffer::View::new(&window).try_retain().expect("prefix"));
        let pointer = window.as_ref().as_ptr();
        let activity = Tracker::begin();
        let result = Tracker::fail_after(0, || {
            if pair {
                window.write_pair(b"e", b"fgh")
            } else {
                window.write_slices([b"e", b"fgh"])
            }
        });
        activity.finish().assert_idle();
        assert_eq!(
            result,
            Err(storage::AllocError::Alloc(Allocation(alloc::Exhausted)))
        );
        let expected: &[u8] = if pair { b"abcde" } else { b"abcd" };
        assert_eq!(window.as_ref(), expected);
        assert_eq!(window.remaining(), expected.len());
        assert_eq!(window.as_ref().as_ptr(), pointer);
        assert_eq!(spare(&window, 0), capacity - expected.len());
        if let Some(retained) = retained {
            assert_eq!(retained.as_ref(), b"abcd");
            assert_eq!(retained.as_ref().as_ptr(), pointer);
        }
    }
}

#[test]
fn grows_initialized_batch() {
    for (allowed, room) in [(1, 7), (0, 0)] {
        let mut window =
            Snapshot::<16>::try_copy(b"abc", num::NonZero::<usize>::MIN.saturating_add(7))
                .expect("partially initialized allocation");
        let (result, resizes) = Tracker::resizes(|| {
            Tracker::fail_after(allowed, || window.write_slices([&b"de"[..], b"fghi"]))
        });
        result.expect("growth preserves the admitted prefix and batch");
        assert_eq!(resizes, 1);
        assert_eq!(window.as_ref(), b"abcdefghi");
        assert_eq!(spare(&window, 0), room);
    }
}

#[test]
fn compacts_batch() {
    let mut window =
        Snapshot::<8>::try_copy(b"abcdefg", num::NonZero::<usize>::MIN.saturating_add(7))
            .expect("window allocation");
    let base = window.as_ref().as_ptr();
    window.try_consume(2).expect("consumed prefix");
    Tracker::assert_idle(|| window.write_slices([&b"h"[..], b"i"]))
        .expect("complete batch fits after compaction");
    assert_eq!(window.as_ref(), b"cdefghi");
    assert_eq!(window.as_ref().as_ptr(), base);
    assert_eq!(spare(&window, 0), 1);
}

#[test]
fn reuses_batch_spare() {
    let bytes = b"cde".as_slice();
    for split in (0..=bytes.len()).map(Some).chain([None]) {
        let mut window = Snapshot::<8>::try_copy(b"ab", num::NonZero::new(6).expect("capacity"))
            .expect("window allocation");
        let retained = buffer::View::new(&window).try_retain().expect("prefix");
        window.try_consume(1).expect("consumed prefix");
        let pointer = window.as_ref().as_ptr();
        Tracker::assert_idle(|| match hint::black_box(split) {
            Some(at) => window.write_slices([&bytes[..at], &bytes[at..]]),
            None => window.write_slice(bytes),
        })
        .expect("whole batch");
        assert_eq!(window.as_ref(), b"bcde");
        assert_eq!(window.as_ref().as_ptr(), pointer);
        assert_eq!(spare(&window, 1), 1);
        assert_eq!(retained.as_ref(), b"ab");
    }
}

#[test]
fn retains_shared_ranges() {
    let capacity = num::NonZero::new(16384).expect("capacity");
    for (src, consumed, extended) in [
        (b"before".as_slice(), 0, b"before!".as_slice()),
        (b"discardlive", 7, b"live!"),
    ] {
        let mut buf = Snapshot::<{ 1 << 20 }>::try_copy(src, capacity).expect("window");
        buf.try_consume(consumed).expect("prefix");
        let snap = buffer::View::new(&buf).try_retain().expect("suffix");
        buf.write_slice(b"!").expect("extend");
        let now = buffer::View::new(&buf).try_retain().expect("extended");
        assert_eq!(snap.as_ref(), &src[consumed..]);
        assert_eq!(now.as_ref(), extended);
        assert_eq!(snap.as_ref().as_ptr(), now.as_ref().as_ptr());
        drop(now);

        assert_eq!(buf.consume_max(usize::MAX), extended.len());
        assert!(buf.is_empty());
        let empty = buffer::View::new(&buf).try_retain().expect("empty");
        assert!(empty.is_empty());
        buf.write_slice(b"later").expect("replace");
        let later = buffer::View::new(&buf).try_retain().expect("replacement");
        assert_eq!(snap.as_ref(), &src[consumed..]);
        assert_eq!(later.as_ref(), b"later");
        assert_ne!(snap.as_ref().as_ptr(), later.as_ref().as_ptr());
    }
}

#[test]
fn grows_retained_prefix() {
    let mut buf = Snapshot::<64>::try_copy(b"prefix", num::NonZero::<usize>::MIN.saturating_add(7))
        .expect("asserted snapshot allocation");
    let held = buffer::View::new(&buf).try_retain().expect("prefix");
    let alloc = held.as_ref().as_ptr();

    buf.write_slice(held.as_ref()).expect("append");
    let current = buffer::View::new(&buf).try_retain().expect("extended");
    assert_eq!(current.as_ref(), b"prefixprefix");
    assert_ne!(current.as_ref().as_ptr(), alloc);
    assert_eq!(held.as_ref(), b"prefix");
}

#[test]
fn transfers_reserved_tail() {
    let cap = num::NonZero::<usize>::MIN.saturating_add(7);
    let (built, cold) = Tracker::measure(|| Snapshot::<16>::try_copy(&[], cap));
    let mut window = built.expect("window");
    assert_eq!(cold[0], 1);
    Tracker::assert_idle(|| window.write_slice(b"abcdef")).expect("prefix");
    window.try_consume(2).expect("consume");
    let peer = Tracker::assert_idle(|| buffer::View::new(&window).try_retain()).expect("retain");
    assert_eq!(peer.as_ref(), b"cdef");
    let owner = Tracker::assert_idle(|| window.freeze());
    assert_eq!(owner.as_ref().as_ptr(), peer.as_ref().as_ptr());
    Tracker::assert_idle(|| drop(peer));
    assert_eq!(owner.as_ref(), b"cdef");
    let last = Tracker::begin();
    drop(owner);
    last.assert_freed(cold[0], cold[1]);
}

#[test]
fn rejects_capacity() {
    let cap = num::NonZero::<usize>::MIN.saturating_add(8);
    let built = Tracker::assert_idle(|| Snapshot::<8>::try_copy(&[], cap));
    assert!(matches!(built, Err(storage::AllocError::Capacity(error))
        if error.into_parts() == (cap, 8)));
    let result = Tracker::assert_idle(|| Snapshot::<0>::try_copy(&[], num::NonZero::<usize>::MIN));
    assert!(matches!(result, Err(storage::AllocError::Capacity(error))
            if error.into_parts() == (num::NonZero::<usize>::MIN, 0)));
}

#[test]
fn initializes_capacity() {
    let floor = num::NonZero::<usize>::MIN.saturating_add(3);
    for (src, room) in [(&b""[..], 4), (&b"abc"[..], 1), (&b"abcde"[..], 3)] {
        let (built, allocs) = Tracker::count(|| Snapshot::<16>::try_copy(src, floor));
        let window = built.expect("initial copy");
        assert_eq!(allocs, 1);
        assert_eq!(window.as_ref(), src);
        assert_eq!(spare(&window, 0), room);
    }
    let (built, allocs) =
        Tracker::count(|| Tracker::fail_after(0, || Snapshot::<16>::try_copy(b"abcde", floor)));
    let window = built.expect("required capacity fallback");
    assert_eq!(allocs, 1);
    assert_eq!(window.as_ref(), b"abcde");
    assert_eq!(spare(&window, 0), 0);
    let (built, allocs) =
        Tracker::count(|| Tracker::fail_after(0, || Snapshot::<16>::try_copy(b"abcdefgh", floor)));
    assert!(matches!(
        built,
        Err(storage::AllocError::Alloc(Allocation(_)))
    ));
    assert_eq!(allocs, 0);
    let over = num::NonZero::<usize>::MIN.saturating_add(16);
    for (src, initial) in [
        (&b""[..], over),
        (&b"abcdefghijklmnopq"[..], floor),
        (&b"abcdefghijklmnopqr"[..], over),
    ] {
        let built = Tracker::assert_idle(|| Snapshot::<16>::try_copy(src, initial));
        assert!(matches!(built, Err(storage::AllocError::Capacity(error))
            if error.into_parts() == (over, 16)));
    }
}
