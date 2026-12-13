pub mod common;

use std::{cell::Cell, ops::Bound, ptr};

use common::buffer::{Bounds, Redirect, domain::Capacity};
use o3::buffer::{self, Residency as _, pool, resident, storage, write::consume::Consume};

#[test]
fn rejects_oversize() {
    let mut bytes = storage::Shared::try_from(&mut b"abc".to_vec())
        .expect("vector sharing must allocate metadata");
    Capacity(3).rejects(bytes.try_consume(4), 4);
    assert_eq!(bytes.as_ref(), b"abc");
    bytes
        .try_consume(1)
        .expect("a valid prefix remains consumable after rejection");
    assert_eq!(bytes.as_ref(), b"bc");
    assert_eq!(bytes.consume_max(1), 1);
    bytes.try_consume(1).expect("the remaining one-byte target");
    assert!(bytes.as_ref().is_empty());
}

#[test]
fn discards_bounded() {
    use o3::{
        base::num::bounded::raw::U32,
        buffer::{bytes::bounded::Value, raw::Input},
    };

    let mut bytes = *b"abcdef";
    let pointer = bytes.as_ptr();
    let mut owner = Value::try_new(bytes.as_mut_slice())
        .map_err(|error| error.into_parts().1)
        .expect("bounded owner");
    let limit = U32::exact::<3>();
    assert_eq!(Input::from(&mut owner).discard(limit), None);
    assert_eq!(owner.as_ref(), b"def");
    assert_eq!(owner.as_ref().as_ptr(), pointer.wrapping_add(3));
    assert_eq!(
        Input::from(&mut owner).discard(limit),
        Some(U32::exact::<0>())
    );
    assert!(owner.as_ref().is_empty());
    assert_eq!(Input::from(&mut owner).discard(limit), Some(limit));
}

#[test]
fn rejects_redirected_bound() {
    let mut routed = Redirect {
        source: *b"abc",
        target: storage::Shared::try_copy(b"x").expect("target"),
    };
    assert_eq!(routed.remaining(), 3);
    Capacity(1).rejects(routed.try_consume(2), 2);
    assert_eq!(routed.target.as_ref(), b"x");
    assert_eq!(routed.consume_max(2), 1);
    assert!(routed.target.is_empty());
    assert_eq!(routed.source.as_slice(), b"abc");
}

#[test]
fn keeps_source_borrow() {
    let owner = storage::Shared::<resident::State<'_>>::from(b"abcdef".as_slice());
    let narrowed = {
        let view = buffer::View::new(&owner).get(1..5).expect("outer");
        view.get(1..3).expect("inner")
    };
    assert_eq!(narrowed.as_slice(), b"cd");
    assert!(ptr::eq(narrowed.as_slice(), &owner.as_ref()[2..4]));
}

#[test]
fn projects_vec_range() {
    let mut bytes = Vec::from(&b"0123456789"[..]);
    let base = bytes.as_ptr();
    let capacity = bytes.capacity();
    let owner =
        (storage::Shared::try_from(&mut bytes)).expect("vector sharing must allocate metadata");
    let shared = owner.project(2..8).expect("the vector range must project");

    assert_eq!(shared.as_ref().as_ptr(), base.wrapping_add(2));
    assert_eq!(shared.as_ref(), b"234567");
    assert_eq!(shared.resident(), capacity);

    let calls = Cell::new(0);
    let view = shared
        .try_get(Bounds {
            range: (Bound::Excluded(0), Bound::Included(4)),
            calls: &calls,
        })
        .expect("the shared range retains")
        .expect("the range is contained");
    assert_eq!(calls.get(), 123);
    assert_eq!(view.as_ref().as_ptr(), base.wrapping_add(3));
    assert_eq!(view.as_ref(), b"3456");
    assert_eq!(view.resident(), capacity);

    calls.set(0);
    let rejected = shared
        .try_get(Bounds {
            range: (Bound::Excluded(usize::MAX), Bound::Unbounded),
            calls: &calls,
        })
        .expect("overflowed bounds need no retained edge");
    assert_eq!((rejected.is_none(), calls.get()), (true, 13));
}

#[test]
fn keeps_backing_layout() {
    let shared = storage::Shared::try_copy(b"0123456789").expect("owner");
    let [part, overlap] =
        [2..8, 3..9].map(|range| shared.try_get(range).expect("retain").expect("range"));
    assert!(ptr::eq(part.as_ref(), &shared.as_ref()[2..8]));
    assert!(ptr::eq(overlap.as_ref(), &shared.as_ref()[3..9]));
    assert_eq!(part.resident(), shared.resident());
    assert_eq!(overlap.resident(), shared.resident());

    let copied = storage::Shared::try_copy(shared.as_ref()).expect("copy");
    assert_eq!(copied.as_ref(), shared.as_ref());
    assert_ne!(copied.as_ref().as_ptr(), shared.as_ref().as_ptr());
}

#[test]
fn bounds_follow_window() {
    let owner = storage::Shared::try_copy(b"abcdefgh").expect("owner");
    let window = buffer::View::new(&owner).try_get(2..6).expect("window");
    for start in 0..=6 {
        for end in 0..=6 {
            let result = window.try_get(start..end);
            if start <= end && end <= 4 {
                let view = result.expect("subrange");
                let retained = view.try_retain().expect("retain");
                assert_eq!(retained.as_ref(), &b"cdef"[start..end]);
                if !retained.is_empty() {
                    assert_eq!(retained.as_ref().as_ptr(), view.as_slice().as_ptr());
                }
            } else {
                assert!(matches!(result, Err(error) if
                    (error.start(), error.end(), error.len()) == (start, end, 4)));
            }
        }
    }
}

#[test]
fn releases_empty_ranges() {
    let pool = (pool::Pool::try_new(1, 16)).expect("one byte slot must allocate");
    let frozen = pool
        .try_copy_mut(b"abc")
        .expect("three bytes fit the slot")
        .expect("the slot is vacant")
        .freeze();
    let shared = frozen.into_shared();
    let first = shared
        .try_get(1..1)
        .expect("empty range needs no retained edge")
        .expect("empty range is contained");
    let second = buffer::View::new(&shared)
        .get(2..2)
        .expect("empty range is contained")
        .try_retain()
        .expect("empty range needs no retained edge");
    let third = buffer::raw::Retained::prefix(shared, 0);
    assert_eq!(pool.available(), 1);
    assert!(first.is_empty());
    assert!(second.as_ref().is_empty());
    assert!(third.as_ref().is_empty());
}
